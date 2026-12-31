//! Applies engine events to a pane. Port of the GTK `dispatch.rs`.
//!
//! The match has no catch-all arm on purpose: a new engine event must not compile until it has
//! been decided what it does here.

use boxxy_claw_protocol::characters::{CHARACTER_CACHE, find_character_exact};
use boxxy_claw_protocol::{
    AgentStatus, ClawEngineEvent, FileDiff, PersistentClawRow, ProjectRules, SessionUsage,
    TaskStatus, TurnTraceItem, UsageWrapper, busy_tool_label, coalesce_restored_history,
};
use boxxy_claw_ui::live_turn::FinishedTurn;
use boxxy_claw_widget::{BtwAgent, BtwExchange, ComposerDraft, ComposerOp, OverlayState, Proposal};
use rune::TextEdit;

use super::{ClawEffect, ClawSession, PaneState};

/// Applies `event` and returns the work it asks for.
pub fn reduce(pane: &mut PaneState, event: ClawEngineEvent) -> Vec<ClawEffect> {
    let effects = apply(pane, event);
    pane.sync_claw_badge();
    effects
}

#[expect(clippy::too_many_lines, reason = "one arm per engine event")]
fn apply(pane: &mut PaneState, event: ClawEngineEvent) -> Vec<ClawEffect> {
    let pane_id = pane.id.clone();
    let aborted = pane.claw_mut().ignoring_aborted_turn;
    match event {
        ClawEngineEvent::Identity {
            agent_name,
            character_id,
            pinned,
            web_search_enabled,
            vibe_enabled,
            total_tokens,
            context_tokens,
            context_window,
            total_cost_usd,
        } => {
            let color = find_character_exact(
                &CHARACTER_CACHE.load(),
                &character_id,
                &[agent_name.as_str()],
            )
            .map(|c| c.config.color.clone());
            pane.passive_badge.character_name = Some(agent_name.clone());
            pane.passive_badge.character_hex.clone_from(&color);
            pane.passive_badge.is_evicted = false;
            pane.is_pinned = pinned;
            pane.is_web_search = web_search_enabled;
            pane.is_vibe = vibe_enabled;
            let overlay = pane.overlay_mut();
            overlay.has_session = true;
            overlay.agent_name = Some(agent_name.clone());
            overlay.indicator.agent_name = Some(agent_name);
            overlay.indicator.character_color = color;
            overlay.picker.selected_id = (!overlay.incognito).then_some(character_id);
            overlay.msgbar.is_pinned = pinned;
            overlay.msgbar.is_web_search = web_search_enabled;
            overlay.msgbar.is_vibe = vibe_enabled;
            pane.sync_btw_agent();
            pane.set_claw_active(true);

            let fresh = total_tokens == 0 && context_tokens == 0 && total_cost_usd == 0.0;
            let usage = &mut pane.claw_mut().usage;
            let tools_used = if fresh { 0 } else { usage.tools_used };
            let prompt_cache = usage.prompt_cache.filter(|_| !fresh);
            *usage = SessionUsage {
                tools_used,
                prompt_cache,
                ..*usage
            };
            set_usage(
                usage,
                total_tokens,
                context_tokens,
                context_window,
                total_cost_usd,
            );
        }
        ClawEngineEvent::UsageUpdated {
            total_tokens,
            context_tokens,
            context_window,
            total_cost_usd,
        } => set_usage(
            &mut pane.claw_mut().usage,
            total_tokens,
            context_tokens,
            context_window,
            total_cost_usd,
        ),
        ClawEngineEvent::PinStatusChanged(on) => {
            pane.is_pinned = on;
            pane.overlay_mut().msgbar.is_pinned = on;
        }
        // The list of conversations is read again, which the app does.
        ClawEngineEvent::TitleChanged(_) => {}
        ClawEngineEvent::WebSearchStatusChanged(on) => {
            pane.is_web_search = on;
            pane.overlay_mut().msgbar.is_web_search = on;
        }
        ClawEngineEvent::VibeStatusChanged(on) => {
            pane.is_vibe = on;
            pane.overlay_mut().msgbar.is_vibe = on;
        }

        ClawEngineEvent::SessionStateChanged { status, .. } => {
            let settled = matches!(
                status,
                AgentStatus::Waiting
                    | AgentStatus::Sleep
                    | AgentStatus::Off
                    | AgentStatus::Faulted { .. }
            );
            pane.set_claw_status(status);
            if settled {
                pane.claw_mut().ignoring_aborted_turn = false;
                pane.settle_claw_turn();
            }
        }
        ClawEngineEvent::AgentThinking {
            is_thinking: true,
            agent_name,
            character_id,
        } => {
            if aborted {
                return Vec::new();
            }
            if !agent_name.is_empty() || !character_id.is_empty() {
                pane.timeline_mut()
                    .ensure_live_turn(&agent_name, &character_id);
            }
            if !pane.is_claw_drawer_visible() && !pane.has_foreground_process() {
                pane.reveal_claw_drawer();
            }
            pane.overlay_mut().set_thinking(None);
        }
        ClawEngineEvent::AgentThinking {
            is_thinking: false, ..
        } => {
            pane.claw_mut().ignoring_aborted_turn = false;
            if aborted {
                pane.settle_claw_turn();
            } else {
                pane.timeline_mut().stop_live_turn();
            }
            // A proposal may already be waiting; only a busy drawer goes back to Idle.
            if pane.is_claw_thinking() {
                pane.overlay_mut().set_idle();
            }
        }

        ClawEngineEvent::UserMessage {
            content,
            images,
            text_attachments,
        } => {
            let claw = pane.claw_mut();
            claw.ignoring_aborted_turn = false;
            // Commands sent before the prompt that just started have been handled too.
            let mut started = false;
            claw.sent.retain(|s| {
                let done = !started && !s.queued;
                started |= done && s.starts_turn;
                !done
            });
            pane.settle_claw_turn();
            pane.timeline_mut()
                .push_user_row(&pane_id, content, images, text_attachments);
            pane.overlay_mut().has_session = true;
        }
        ClawEngineEvent::ToolCallStarted {
            agent_name,
            character_id,
            tool_name,
        } => {
            if !aborted {
                let label = busy_tool_label(&tool_name, false);
                pane.timeline_mut()
                    .ensure_live_turn(&agent_name, &character_id)
                    .active_status = Some(label.clone());
                pane.overlay_mut().set_thinking(Some(label));
            }
        }
        ClawEngineEvent::TurnTraceProgress {
            agent_name,
            character_id,
            item,
            active_status,
        } => {
            if !aborted {
                let timeline = pane.timeline_mut();
                let live = timeline.ensure_live_turn(&agent_name, &character_id);
                if active_status.is_some() {
                    live.active_status = active_status;
                }
                if let Some(item) = item {
                    timeline.push_live_trace(item);
                }
            }
        }
        ClawEngineEvent::AssistantTextDelta {
            agent_name,
            character_id,
            text,
        } => {
            if !aborted {
                let live = pane
                    .timeline_mut()
                    .ensure_live_turn(&agent_name, &character_id);
                live.active_status = None;
                // Despite its name, this is the whole text so far.
                live.streamed_prose = text;
            }
        }
        ClawEngineEvent::DiagnosisComplete {
            agent_name,
            character_id,
            diagnosis,
            trace,
            usage,
            typewriter,
        } => {
            record_turn(pane, usage.as_ref());
            pane.timeline_mut().finish_turn(
                &pane_id,
                FinishedTurn {
                    agent_name,
                    character_id,
                    diagnosis,
                    command: None,
                    trace,
                    usage,
                    typewriter,
                },
            );
            if !pane.has_foreground_process() {
                pane.reveal_claw_drawer();
            }
            pane.overlay_mut().set_idle();
            return vec![ClawEffect::Bell];
        }

        ClawEngineEvent::InjectCommand {
            agent_name,
            character_id,
            command,
            diagnosis,
            trace,
            target_pane_id,
            target_pane_label,
            auto_approve,
            usage,
        } => {
            record_turn(pane, usage.as_ref());
            pane.timeline_mut().finish_turn(
                &pane_id,
                FinishedTurn {
                    agent_name,
                    character_id,
                    diagnosis,
                    command: Some(command.clone()),
                    trace,
                    usage,
                    typewriter: false,
                },
            );
            if !auto_approve {
                pane.show_claw_proposal(Proposal::Command {
                    command,
                    // It is only a suggestion, so no rule would start it.
                    rule: None,
                    trust_folder: None,
                    cwd: None,
                    target_pane_id,
                    target_pane_label,
                });
                return vec![ClawEffect::Bell];
            }
            let target = target_pane_id.filter(|t| !t.is_empty() && *t != pane_id);
            pane.overlay_mut().set_idle();
            if target.is_some() {
                pane.reveal_claw_drawer();
            } else {
                pane.close_claw_drawer();
            }
            return vec![ClawEffect::RunCommand {
                target,
                line: command,
                engine_waits: false,
            }];
        }
        ClawEngineEvent::ProposeTerminalCommand {
            agent_name,
            character_id,
            command,
            explanation,
            rule,
            trust_folder,
            cwd,
            target_pane_id,
            target_pane_label,
            auto_approve,
            usage,
        } => {
            record_turn(pane, usage.as_ref());
            if aborted {
                return Vec::new();
            }
            let live = pane
                .timeline_mut()
                .ensure_live_turn(&agent_name, &character_id);
            if auto_approve {
                live.active_status = Some(format!("Running `{command}`…"));
                return pane.run_proposed_command(command, target_pane_id);
            }
            live.working = false;
            live.active_status = None;
            if !explanation.is_empty() {
                live.streamed_prose = explanation;
            }
            pane.show_claw_proposal(Proposal::Command {
                command,
                rule,
                trust_folder,
                cwd,
                target_pane_id,
                target_pane_label,
            });
            return vec![ClawEffect::Bell];
        }
        ClawEngineEvent::ProposeFileWrite {
            agent_name,
            character_id,
            path,
            content,
            diff,
            trust_folder,
            auto_approve,
            usage,
        } => {
            record_turn(pane, usage.as_ref());
            if aborted {
                return Vec::new();
            }
            let diff = diff.unwrap_or_else(|| FileDiff::fallback_new(&path, &content));
            let timeline = pane.timeline_mut();
            let live = timeline.ensure_live_turn(&agent_name, &character_id);
            if auto_approve {
                timeline.push_live_trace(TurnTraceItem::Edit {
                    diff,
                    auto_approved: true,
                });
                return Vec::new();
            }
            live.working = false;
            live.active_status = None;
            live.pending_diff = Some(diff.clone());
            pane.show_claw_proposal(Proposal::FileWrite {
                path,
                content,
                diff: Some(diff),
                trust_folder,
            });
            return vec![ClawEffect::Bell];
        }
        ClawEngineEvent::ProposeFileDelete {
            agent_name,
            character_id,
            path,
            usage,
        } => {
            return ask_approval(
                pane,
                &agent_name,
                &character_id,
                usage.as_ref(),
                format!("Confirm deleting `{path}`…"),
                Proposal::FileDelete { path },
            );
        }
        ClawEngineEvent::ProposeKillProcess {
            agent_name,
            character_id,
            pid,
            process_name,
            usage,
        } => {
            return ask_approval(
                pane,
                &agent_name,
                &character_id,
                usage.as_ref(),
                format!("Confirm killing {process_name} (PID {pid})…"),
                Proposal::KillProcess {
                    pid,
                    name: process_name,
                },
            );
        }
        ClawEngineEvent::ProposeBackgroundCommand {
            agent_name,
            character_id,
            command,
            explanation,
            rule,
            trust_folder,
            usage,
        } => {
            return ask_approval(
                pane,
                &agent_name,
                &character_id,
                usage.as_ref(),
                format!("Confirm launching `{command}`…"),
                Proposal::BackgroundCommand {
                    command,
                    explanation,
                    rule,
                    trust_folder,
                },
            );
        }
        ClawEngineEvent::ProposeGetClipboard {
            agent_name,
            character_id,
            usage,
        } => {
            return ask_approval(
                pane,
                &agent_name,
                &character_id,
                usage.as_ref(),
                "Confirm clipboard read…".to_string(),
                Proposal::GetClipboard,
            );
        }
        ClawEngineEvent::ProposeSetClipboard {
            agent_name,
            character_id,
            text,
            usage,
        } => {
            return ask_approval(
                pane,
                &agent_name,
                &character_id,
                usage.as_ref(),
                "Confirm clipboard write…".to_string(),
                Proposal::SetClipboard(text),
            );
        }
        ClawEngineEvent::ProposalResolved { approved, .. } => {
            if approved {
                pane.claw_mut().ignoring_aborted_turn = false;
                if let Some(live) = pane.timeline_mut().live_turn_mut() {
                    live.pending_diff = None;
                    live.active_status = None;
                    live.working = true;
                }
            } else {
                pane.settle_claw_turn();
            }
            pane.overlay_mut().set_idle();
        }

        ClawEngineEvent::ToolResult {
            tool_name,
            result,
            usage,
            ..
        } => {
            let totals = &mut pane.claw_mut().usage;
            totals.tools_used = totals.tools_used.saturating_add(1);
            if let Some(usage) = &usage {
                totals.record_side_turn(usage);
            }
            if tool_name == "run_background_command" {
                if let Some(notice) = background_notice(&result) {
                    pane.timeline_mut().push_system_row(&pane_id, notice);
                }
                let overlay = pane.overlay_mut();
                if matches!(overlay.overlay_state, OverlayState::Pending) {
                    overlay.set_idle();
                }
            }
        }
        ClawEngineEvent::SystemMessage { text } => {
            pane.timeline_mut().push_system_row(&pane_id, text);
        }
        ClawEngineEvent::LazyErrorIndicator { visible, .. } => {
            pane.passive_badge.lazy_error = visible;
        }
        ClawEngineEvent::DismissDrawer => {
            pane.claw_mut().ignoring_aborted_turn = false;
            pane.settle_claw_turn();
            pane.overlay_mut().set_idle();
            pane.close_claw_drawer();
        }

        ClawEngineEvent::QueueUpdated { items, paused } => {
            pane.claw_mut().sent.retain_mut(|s| {
                let waiting = items.iter().any(|i| i.id == s.id);
                let left_queue = s.queued && !waiting;
                s.queued = waiting;
                !left_queue
            });
            pane.timeline_mut().set_queue(&items, paused);
        }
        ClawEngineEvent::QueuedPromptRecalled { id, fallback_text } => {
            let sent = &mut pane.claw_mut().sent;
            let draft = match sent.iter().position(|s| s.id == id) {
                Some(i) => sent.remove(i).draft,
                None => ComposerDraft {
                    edit: TextEdit::new(fallback_text),
                    attachments: Default::default(),
                },
            };
            let msgbar = &mut pane.overlay_mut().msgbar;
            msgbar.queue(ComposerOp::Restore(Box::new(draft)));
            msgbar.queue(ComposerOp::Focus);
        }
        ClawEngineEvent::RestoreHistory(rows) => {
            let tools_used = rows
                .iter()
                .filter(|r| {
                    matches!(
                        r,
                        PersistentClawRow::ToolCall { .. } | PersistentClawRow::ProcessList { .. }
                    )
                })
                .count() as u64;
            // `/clear` restores no rows, but the conversation and its usage go on.
            if !rows.is_empty() {
                let usage = &mut pane.claw_mut().usage;
                usage.prompt_cache = None;
                for row in &rows {
                    if let PersistentClawRow::Diagnosis { usage: Some(u), .. }
                    | PersistentClawRow::Suggested { usage: Some(u), .. } = row
                    {
                        usage.note_prompt_cache(u);
                    }
                }
            }
            let mut rows = coalesce_restored_history(rows);
            rows.retain(PersistentClawRow::is_overlay_visible);
            let claw = pane.claw_mut();
            claw.ignoring_aborted_turn = false;
            claw.usage.tools_used = tools_used;
            claw.sent.clear();
            pane.timeline_mut().restore(rows);
            return pane.reset_btw();
        }
        ClawEngineEvent::Evicted => {
            let claw = pane.claw_mut();
            claw.ignoring_aborted_turn = false;
            claw.tasks.clear();
            claw.project_rules = ProjectRules::default();
            claw.sent.clear();
            // While a new session is opening, only the old one it would replace is gone.
            match &mut claw.session {
                ClawSession::Claiming { previous, .. } => *previous = None,
                session => *session = ClawSession::Evicted,
            }
            pane.settle_claw_turn();
            let timeline = pane.timeline_mut();
            timeline.set_queue(&[], false);
            timeline.push_system_row(
                &pane_id,
                "Agent was EVICTED because the session was resumed in another pane.",
            );
            pane.set_claw_commands(Vec::new());
            pane.is_vibe = false;
            let _ = pane.reset_btw();
            let overlay = pane.overlay_mut();
            overlay.msgbar.is_vibe = false;
            overlay.set_idle();
            pane.close_claw_drawer();
            pane.set_claw_active(false);
            pane.passive_badge.is_evicted = true;
        }

        ClawEngineEvent::BtwProgress {
            request_id,
            agent_name,
            character_id,
            active_status,
            text_delta,
        } => {
            let agent = BtwAgent {
                name: agent_name,
                character_id,
            };
            pane.overlay_mut().btw.on_progress(
                request_id,
                agent,
                active_status,
                text_delta.as_deref(),
            );
        }
        ClawEngineEvent::BtwComplete {
            request_id,
            agent_name,
            character_id,
            question,
            answer,
            model_label,
            duration_ms,
            usage,
            error,
        } => {
            if let Some(usage) = &usage {
                pane.claw_mut().usage.record_side_turn(usage);
            }
            let who = match agent_name.trim() {
                "" => "Claw".to_string(),
                name => name.to_string(),
            };
            let exchange = BtwExchange {
                agent: BtwAgent {
                    name: agent_name,
                    character_id,
                },
                question,
                answer,
                error,
                model_label,
                duration_ms,
                prior: None,
            };
            let unread = pane.overlay_mut().btw.on_complete(request_id, exchange);
            if unread && !pane.is_claw_drawer_visible() {
                return vec![ClawEffect::Notify {
                    title: format!(
                        "{who} answered your /btw question — open Claw (Ctrl+/) to view"
                    ),
                    body: None,
                }];
            }
        }
        ClawEngineEvent::TaskStatusChanged { tasks, .. } => pane.claw_mut().tasks = tasks,
        ClawEngineEvent::ProjectRulesChanged(rules) => pane.claw_mut().project_rules = rules,
        ClawEngineEvent::CommandsChanged(commands) => pane.set_claw_commands(commands),
        ClawEngineEvent::TaskCompleted {
            agent_name,
            character_id,
            message,
            ..
        } => {
            return vec![
                ClawEffect::Bell,
                ClawEffect::Alert {
                    agent_name,
                    character_id,
                    summary: message,
                    is_reminder: true,
                },
            ];
        }
        ClawEngineEvent::LongTaskCompleted {
            agent_name,
            character_id,
            message,
            ..
        } => {
            return vec![
                ClawEffect::Bell,
                ClawEffect::Alert {
                    agent_name,
                    character_id,
                    summary: Some(message),
                    is_reminder: false,
                },
            ];
        }

        ClawEngineEvent::FocusPane => return vec![ClawEffect::FocusPane],
        ClawEngineEvent::RequestCwdSwitch { path } => {
            pane.overlay_mut().folder_offer = None;
            if !pane.is_in_folder(&path) {
                return vec![ClawEffect::CheckFolder(path)];
            }
        }
        ClawEngineEvent::RequestScrollback {
            target_pane_id,
            max_lines,
            offset_lines,
            request_id,
            ..
        } => {
            return vec![ClawEffect::Scrollback {
                target: target_pane_id.filter(|t| !t.is_empty() && *t != pane_id),
                max_lines,
                offset_lines,
                request_id,
            }];
        }
        ClawEngineEvent::RequestSpawnAgent {
            location,
            intent,
            request_id,
            ..
        } => {
            return vec![ClawEffect::SpawnAgent {
                location,
                intent,
                request_id,
            }];
        }
        ClawEngineEvent::RequestCloseAgent {
            target_agent_name,
            target_pane_id,
        } => {
            return vec![ClawEffect::CloseAgent {
                agent_name: target_agent_name,
                pane_id: target_pane_id,
            }];
        }
        ClawEngineEvent::InjectKeystrokes {
            target_agent_name,
            target_pane_id,
            keys,
        } => {
            return vec![ClawEffect::InjectKeys {
                agent_name: target_agent_name,
                pane_id: target_pane_id,
                keys,
            }];
        }
        ClawEngineEvent::RequestReattachShell { pid, cwd } => {
            return vec![ClawEffect::ReattachShell { pid, cwd }];
        }
        // The daemon delivers this to the agent that asked; no pane shows it.
        ClawEngineEvent::DelegatedTaskReply { .. } => {}
    }
    Vec::new()
}

/// Shows an approval that has no other place in the conversation than the live row.
fn ask_approval(
    pane: &mut PaneState,
    agent_name: &str,
    character_id: &str,
    usage: Option<&UsageWrapper>,
    status: String,
    proposal: Proposal,
) -> Vec<ClawEffect> {
    record_turn(pane, usage);
    if pane.claw_mut().ignoring_aborted_turn {
        return Vec::new();
    }
    let live = pane
        .timeline_mut()
        .ensure_live_turn(agent_name, character_id);
    live.working = false;
    live.active_status = Some(status);
    pane.show_claw_proposal(proposal);
    vec![ClawEffect::Bell]
}

fn record_turn(pane: &mut PaneState, usage: Option<&UsageWrapper>) {
    if let Some(usage) = usage {
        pane.claw_mut().usage.record_turn(usage);
    }
}

fn set_usage(
    usage: &mut SessionUsage,
    total_tokens: u64,
    context_tokens: u64,
    context_window: Option<u64>,
    cost_usd: f64,
) {
    usage.total_tokens = total_tokens;
    usage.context_tokens = context_tokens;
    usage.context_window = context_window.filter(|&w| w > 0);
    usage.cost_usd = if cost_usd.is_finite() && cost_usd >= 0.0 {
        cost_usd
    } else {
        0.0
    };
}

fn background_notice(result: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(result).ok()?;
    let ok = value
        .get("success")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let message = value.get("message")?.as_str()?;
    Some(format!("{} {message}", if ok { "⚙" } else { "✗" }))
}

impl PaneState {
    /// True while a reminder or scheduled task is waiting to run.
    #[must_use]
    pub fn has_pending_claw_task(&self) -> bool {
        self.claw
            .as_ref()
            .is_some_and(|c| c.tasks.iter().any(|t| t.status == TaskStatus::Pending))
    }
}
