use super::log::{CommandLog, keep_recent, last_line};
use super::*;
use std::time::Instant;

const SOON: Option<Duration> = Some(Duration::from_secs(10));

fn jobs(dir: &tempfile::TempDir) -> Jobs {
    Jobs {
        log_dir: Some(dir.path().join("logs")),
        ..Jobs::default()
    }
}

async fn start(jobs: &Jobs, command: &str) -> CommandInfo {
    jobs.start("chat".into(), command.into(), "/".into())
        .await
        .expect("start")
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let start = Instant::now();
    while !done().await {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn output_can_be_read_while_the_command_runs() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let info = start(&jobs, "echo out; echo err >&2; sleep 100").await;
    until("no output", async || {
        jobs.output(&info.id, 1000).await.unwrap() == "out\nerr\n"
    })
    .await;

    let waited = jobs
        .wait(&info.id, Some(Duration::from_millis(20)))
        .await
        .unwrap();
    assert!(waited.is_running());
    assert_eq!((waited.exit_code, waited.last_line.as_str()), (None, "err"));
    assert!(is_live_log(Path::new(&info.log_path)));

    let stopped = jobs.stop(&info.id).await.unwrap();
    assert_eq!(stopped.state, CommandState::Stopped);
    assert_eq!(stopped.exit_code, Some(128 + libc::SIGTERM));
    assert!(!is_live_log(Path::new(&info.log_path)));
}

#[tokio::test]
async fn reports_exit_codes_signals_and_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let failed = start(&jobs, "pwd; exit 7").await;
    let failed = jobs.wait(&failed.id, SOON).await.unwrap();
    assert_eq!(failed.state, CommandState::Exited);
    assert_eq!(failed.exit_code, Some(7));
    assert_eq!(jobs.output(&failed.id, 1000).await.unwrap(), "/\n");

    let killed = start(&jobs, "kill -SEGV $$").await;
    let killed = jobs.wait(&killed.id, SOON).await.unwrap();
    assert_eq!(killed.state, CommandState::Exited);
    assert_eq!(killed.exit_code, Some(128 + libc::SIGSEGV));

    let missing = jobs
        .start("chat".into(), "true".into(), "/does/not/exist".into())
        .await;
    assert!(missing.unwrap_err().to_string().contains("/does/not/exist"));
}

#[tokio::test]
async fn a_command_that_ignores_sigterm_is_killed() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let info = start(
        &jobs,
        "trap '' TERM; echo ready; while true; do sleep 1; done",
    )
    .await;
    until("not ready", async || {
        !jobs.output(&info.id, 100).await.unwrap().is_empty()
    })
    .await;
    let begin = Instant::now();
    let stopped = jobs.stop(&info.id).await.unwrap();
    assert!(begin.elapsed() >= STOP_GRACE);
    assert_eq!(stopped.exit_code, Some(128 + libc::SIGKILL));
}

#[tokio::test]
async fn stopping_leaves_no_children() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let info = start(&jobs, "sleep 100 & sleep 100").await;
    let pid = jobs.get(&info.id).unwrap().pid;
    assert!(group_is_alive(pid));
    jobs.stop(&info.id).await.unwrap();
    assert!(!group_is_alive(pid));
}

#[tokio::test]
async fn a_shell_that_left_something_running_is_not_done() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let info = start(&jobs, "sleep 100 & echo started").await;
    until("no output", async || {
        !jobs.output(&info.id, 100).await.unwrap().is_empty()
    })
    .await;
    let waited = jobs
        .wait(&info.id, Some(Duration::from_millis(200)))
        .await
        .unwrap();
    assert!(waited.is_running());
    let pid = jobs.get(&info.id).unwrap().pid;
    jobs.stop(&info.id).await.unwrap();
    assert!(!group_is_alive(pid));
}

/// Such a process cannot be stopped with the group, but it must not block the answer.
#[tokio::test]
async fn a_process_that_left_the_group_is_not_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let info = start(&jobs, "setsid sleep 15 & echo $!; sleep 100").await;
    until("no output", async || {
        !jobs.output(&info.id, 100).await.unwrap().is_empty()
    })
    .await;
    let begin = Instant::now();
    jobs.stop(&info.id).await.unwrap();
    assert!(begin.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn limits_running_commands_per_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    for _ in 0..MAX_RUNNING_PER_SESSION {
        start(&jobs, "sleep 100").await;
    }
    let refused = jobs.start("chat".into(), "true".into(), String::new());
    assert!(refused.await.is_err());
    let other = jobs.start("other".into(), "true".into(), String::new());
    assert!(other.await.is_ok());
    assert_eq!(jobs.list("chat").len(), MAX_RUNNING_PER_SESSION);
    assert_eq!(jobs.list("other").len(), 1);

    jobs.stop_all().await;
    assert!(jobs.list("chat").iter().all(|c| !c.is_running()));
    let late = jobs.start("chat".into(), "true".into(), String::new());
    assert!(late.await.is_err());
}

#[tokio::test]
async fn forgets_finished_commands_after_a_while() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let seen = start(&jobs, "true").await;
    let unseen = start(&jobs, "true").await;
    jobs.mark(&unseen.id, CommandMark::Background).unwrap();
    for id in [&seen.id, &unseen.id] {
        jobs.wait(id, SOON).await.unwrap();
        jobs.get(id).unwrap().info.lock().finished_at =
            Some(Utc::now() - chrono::TimeDelta::hours(2));
    }
    let left: Vec<String> = jobs.list("chat").into_iter().map(|c| c.id).collect();
    assert_eq!(left, std::slice::from_ref(&unseen.id));
    jobs.mark(&unseen.id, CommandMark::Reported).unwrap();
    assert!(jobs.list("chat").is_empty());
}

#[tokio::test]
async fn dismissing_keeps_a_log_the_model_was_pointed_to() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    for (max_bytes, kept) in [(1000, false), (20, true)] {
        let info = start(&jobs, "seq 100").await;
        assert_eq!(jobs.wait(&info.id, SOON).await.unwrap().exit_code, Some(0));
        let output = jobs.output(&info.id, max_bytes).await.unwrap();
        assert_eq!(output.contains(&info.log_path), kept);
        jobs.mark(&info.id, CommandMark::Dismissed).unwrap();
        assert!(jobs.get(&info.id).is_err());
        assert_eq!(Path::new(&info.log_path).exists(), kept);
    }
}

#[tokio::test]
async fn the_clean_up_skips_logs_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = jobs(&dir);
    let running = start(&jobs, "sleep 100").await;
    let finished = start(&jobs, "true").await;
    jobs.wait(&finished.id, SOON).await.unwrap();
    let long_ago = std::time::SystemTime::now() - Duration::from_hours(25);
    for info in [&running, &finished] {
        let file = std::fs::File::options()
            .write(true)
            .open(&info.log_path)
            .unwrap();
        file.set_modified(long_ago).unwrap();
    }
    start(&jobs, "true").await;
    assert!(Path::new(&running.log_path).exists());
    assert!(!Path::new(&finished.log_path).exists());
}

#[tokio::test]
async fn a_long_log_keeps_its_beginning_and_end() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    let mut log = CommandLog::with_limits(std::fs::File::create(&path).unwrap(), 100, 50);
    let mut longest = 0;
    for i in 0..500 {
        log.push(format!("ä{i}\n").as_bytes()).await.unwrap();
        longest = longest.max(std::fs::metadata(&path).unwrap().len());
    }
    log.finish().await.unwrap();
    assert!(longest < 300, "{longest}");

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("ä0\nä1\n"));
    assert!(text.ends_with("ä498\nä499\n"));
    let note = text.find("[... ").unwrap();
    assert!((95..=105).contains(&note), "{note}");
    let total: usize = (0..500).map(|i| format!("ä{i}\n").len()).sum();
    let left_out: usize = text[note + 5..].split(' ').next().unwrap().parse().unwrap();
    assert!((total - 152..=total - 145).contains(&left_out));
}

/// A single write that is larger than both limits.
#[tokio::test]
async fn one_huge_write_is_shortened_too() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    let mut log = CommandLog::with_limits(std::fs::File::create(&path).unwrap(), 10, 10);
    let digits = "0123456789".repeat(10);
    log.push(digits.as_bytes()).await.unwrap();
    log.finish().await.unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("0123456789\n\n[... 80 bytes"), "{text}");
    assert!(text.ends_with("...]\n\n0123456789"), "{text}");
}

#[tokio::test]
async fn broken_utf8_and_nul_bytes_become_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    let mut log = CommandLog::new(std::fs::File::create(&path).unwrap());
    let euro = "€".as_bytes();
    log.push(&euro[..1]).await.unwrap();
    log.push(&euro[1..]).await.unwrap();
    log.push(b"a\xffb\0c").await.unwrap();
    log.push(&euro[..2]).await.unwrap();
    log.finish().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "€a\u{FFFD}b\nc\u{FFFD}"
    );
}

#[test]
fn the_last_line_has_text_and_no_colours() {
    let mut recent = String::new();
    keep_recent(&mut recent, &"x".repeat(10_000));
    assert!(recent.len() <= 4096);
    for (output, expected) in [
        ("", ""),
        ("one\ntwo\n\n  \n", "two"),
        (" 10%\r 55%\r", "55%"),
        ("\u{1b}[1;32mok\u{1b}[0m done\n\u{1b}[0m\n", "ok done"),
        ("\u{1b}]0;title\u{7}real\n", "real"),
    ] {
        assert_eq!(last_line(output), expected, "{output:?}");
    }
}
