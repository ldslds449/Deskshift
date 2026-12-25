use super::*;

fn test_run() -> TestRun {
    TestRun {
        woken: vec![],
        profile: "Desk".into(),
        snapshot: None,
        original_inputs: vec![],
        notes: vec![],
        deadline: Instant::now() + TEST_REVERT,
    }
}

#[test]
fn slow_work_does_not_block_and_its_result_arrives() {
    let (go, wait) = mpsc::channel::<()>();
    let work = Work::start(&egui::Context::default(), "x".into(), true, move || {
        wait.recv().unwrap();
        Done::Tested(Ok(test_run()))
    });
    // Still running: polling returns at once.
    assert!(work.poll().is_none());
    go.send(()).unwrap();
    assert!(matches!(work.finish(), Some(Done::Tested(Ok(t))) if t.profile == "Desk"));
}

#[test]
fn a_thread_that_died_is_noticed() {
    let (tx, done) = mpsc::channel();
    let work = Work {
        label: String::new(),
        modal: true,
        done,
    };
    assert!(work.poll().is_none());
    drop(tx);
    assert!(matches!(work.poll(), Some(None)));
    assert!(work.finish().is_none());
}
