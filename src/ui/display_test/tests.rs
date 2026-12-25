use super::*;

#[test]
fn inputs_are_read_before_writes_and_restored_after_partial_failure() {
    let mut config = Config::default();
    let p = config.profile_mut_or_create("Desk");
    for id in ["a", "b"] {
        p.inputs.push(MonitorInput {
            monitor: id.into(),
            name: id.into(),
            input: InputSource(15),
            off_again: false,
        });
    }
    let mut test = TestRun {
        profile: "Desk".into(),
        snapshot: None,
        original_inputs: vec![],
        woken: vec![],
        notes: vec![],
        deadline: Instant::now(),
    };
    let on: HashSet<String> = ["a".to_string(), "b".to_string()].into();
    let original = InputSource(17);
    assert!(check_visible(&config, &config.profiles[0], &on).is_err());
    config.profiles[0].allow_no_display = true;
    assert!(check_visible(&config, &config.profiles[0], &on).is_ok());
    let targets: Vec<_> = config.profiles[0].inputs.iter().collect();
    assert!(
        test.switch_inputs(
            &targets,
            &on,
            |id| if id == "b" {
                bail!("read failed")
            } else {
                Ok(original)
            },
            |_, _| panic!("premature write")
        )
        .is_err()
    );
    assert!(test.original_inputs.is_empty());
    assert!(
        test.switch_inputs(
            &targets,
            &on,
            |_| Ok(original),
            |id, _| if id == "b" {
                bail!("write failed")
            } else {
                Ok(())
            }
        )
        .is_err()
    );
    let mut restored = vec![];
    assert!(
        test.restore_with(
            None,
            |id, value| {
                assert_eq!(value, original);
                restored.push(id.to_owned());
                if id == "b" {
                    bail!("DDC inaccessible")
                }
                Ok(())
            },
            |_| panic!("no layout to restore"),
        )
        .is_err()
    );
    assert_eq!(restored, ["b", "a"]);
}

#[test]
fn a_display_that_is_off_is_restored_after_the_layout() {
    let input = |id: &str| MonitorInput {
        monitor: id.into(),
        name: id.into(),
        input: InputSource(17),
        off_again: false,
    };
    let test = TestRun {
        profile: "Desk".into(),
        snapshot: Some(RawConfig {
            paths: vec![],
            modes: vec![],
            scales: vec![],
        }),
        original_inputs: vec![input("Off"), input("On")],
        woken: vec![],
        notes: vec![],
        deadline: Instant::now(),
    };
    let log = std::cell::RefCell::new(vec![]);
    test.restore_with(
        Some(["on".to_string()].into()),
        |id, _| {
            log.borrow_mut().push(id.to_owned());
            Ok(())
        },
        |_| {
            log.borrow_mut().push("layout".into());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(log.take(), ["On", "layout", "Off"]);
}
