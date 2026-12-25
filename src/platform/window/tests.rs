use super::*;
use std::cell::Cell;

/// Events seen by a handler during whose first event `nested` arrive.
fn run(nested: Vec<Event>, quit: bool) -> Vec<String> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let this: Rc<Cell<*const State>> = Rc::new(Cell::new(std::ptr::null()));
    let (log, ptr) = (seen.clone(), this.clone());
    let mut nested = Some(nested);
    let state = State {
        handler: RefCell::new(Box::new(move |_, ev| {
            log.borrow_mut().push(format!("{ev:?}"));
            for ev in nested.take().into_iter().flatten() {
                // `state` outlives the dispatch below.
                dispatch(unsafe { &*ptr.get() }, ev);
            }
            if quit { Flow::Quit } else { Flow::Continue }
        })),
        pending: RefCell::default(),
        names: RefCell::default(),
        window: MessageWindow {
            hwnd: HWND::default(),
        },
        msgs: super::super::messages(),
    };
    this.set(&state);
    dispatch(
        &state,
        Event::Tray {
            event: 0,
            x: 0,
            y: 0,
        },
    );
    let out = seen.borrow()[1..].to_vec();
    out
}

#[test]
fn state_changes_wait_for_the_handler_in_order() {
    let nested = vec![
        Event::DeviceRemoved("kbd".into()),
        Event::Input {
            device: "kbd".into(),
            kind: InputKind::KeyPress,
        },
        Event::Hotkey(1),
        Event::Timer(1),
        Event::DeviceArrived("kbd".into()),
        Event::ConfigChanged,
    ];
    assert_eq!(
        run(nested, false),
        [
            "DeviceRemoved(\"kbd\")",
            "DeviceArrived(\"kbd\")",
            "ConfigChanged"
        ]
    );
}

#[test]
fn nothing_runs_after_quit() {
    assert!(run(vec![Event::ConfigChanged], true).is_empty());
    // Take the WM_QUIT off this test thread's queue again.
    let mut msg = MSG::default();
    let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) };
}
