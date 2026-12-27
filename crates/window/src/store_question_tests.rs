use boxxy_store::{StoreAction, StoreDialogState, StoreTab, demo_store_state, store_question_view};
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Key, KeyEvent, Mods, Runtime, col, el, text};

use crate::{
    CloseDecision, CloseDialogState, CloseScope, close_dialog_view, demo_close_work,
    store_modal_overlay_view,
};

struct Window {
    rows: usize,
    store: Option<StoreDialogState>,
    closed: bool,
    closing: Option<CloseDialogState>,
    decision: Option<CloseDecision>,
}

/// The Store and what `ask` puts on it, over a window that lost some rows in between. The latter
/// reuses places in Rune's tree from before the Store's, which must not put it below the Store
/// (<https://github.com/anomalyco/rune/issues/11879>).
fn store_with(ask: impl FnOnce(&mut Window)) -> Runtime<Window> {
    let mut rt =
        Runtime::new(
            Window {
                rows: 400,
                store: None,
                closed: false,
                closing: None,
                decision: None,
            },
            |s: &Window, _cx| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                let act = |s: &mut Window, action| {
                    s.closed |= matches!(action, StoreAction::Close);
                    s.store.as_mut().expect("store").apply(action);
                };
                let rows = (0..s.rows).map(|i| el().key(format!("row-{i}")).child(text("row")));
                el().size(1040.0, 720.0)
                    .child(col().key("rows").children(rows))
                    .children(s.store.as_ref().map(|store| {
                        store_modal_overlay_view(store, None, 1040.0, 720.0, &kit, act)
                    }))
                    .children(
                        s.store
                            .as_ref()
                            .and_then(|store| store_question_view(store, &kit, act)),
                    )
                    .children(s.closing.as_ref().map(|closing| {
                        close_dialog_view(closing, &kit, |s: &mut Window, decision, _| {
                            s.decision = Some(decision);
                        })
                    }))
            },
            (1040.0, 720.0),
            Env::new(true, 1.0),
        );
    settle(&mut rt);
    rt.update(|s, _| s.store = Some(demo_store_state(StoreTab::Updates)));
    settle(&mut rt);
    rt.update(|s, _| s.rows = 340);
    settle(&mut rt);
    rt.update(|s, _| ask(s));
    settle(&mut rt);
    rt
}

fn asking() -> Runtime<Window> {
    let rt = store_with(|s| {
        let updates = &mut s.store.as_mut().expect("store").updates;
        updates.question = Some(updates.rows[0].update.key.clone());
    });
    assert!(is_asking(&rt));
    rt
}

fn settle(rt: &mut Runtime<Window>) {
    for _ in 0..60 {
        rt.frame(0.016);
    }
}

fn is_asking(rt: &Runtime<Window>) -> bool {
    let store = rt.state.store.as_ref().expect("store");
    store.updates.question.is_some()
}

#[test]
fn escape_answers_the_question_and_not_the_store() {
    let mut rt = asking();
    let escape = KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    };
    rt.key(escape.clone());
    settle(&mut rt);
    assert!(!is_asking(&rt) && !rt.state.closed);
    rt.key(escape);
    settle(&mut rt);
    assert!(rt.state.closed);
}

#[test]
fn the_question_covers_the_window_and_its_buttons_work() {
    let mut rt = asking();
    let rect = |key: &str| {
        let elements = rt.elements();
        let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
        found.expect("shown").rect
    };
    assert_eq!(rect("store-question-layer"), [0.0, 0.0, 1040.0, 720.0]);
    let (x, y) = rt.find("store-question-cancel").expect("button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(!is_asking(&rt) && !rt.state.closed);
}

#[test]
fn the_close_dialog_works_above_the_store() {
    let mut rt = store_with(|s| {
        s.closing = Some(CloseDialogState {
            scope: CloseScope::Window,
            items: demo_close_work().items,
        });
    });
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    settle(&mut rt);
    assert_eq!(rt.state.decision, Some(CloseDecision::Cancel));
    assert!(!rt.state.closed);
}
