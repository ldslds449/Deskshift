use super::*;

fn dev(id: &str, name: &str) -> AudioDeviceInfo {
    AudioDeviceInfo {
        id: id.into(),
        name: name.into(),
        flow: AudioFlow::Output,
        is_default: false,
    }
}

#[test]
fn resolves_by_id_then_unique_name() {
    let present = [
        dev("{A}", "Speakers"),
        dev("{B}", "Headset"),
        dev("{C}", "Monitor"),
        dev("{D}", "Monitor"),
    ];
    let ep = |id: &str, name: &str| AudioEndpoint {
        id: id.into(),
        name: name.into(),
    };
    assert_eq!(
        resolve(&present, &ep("{a}", "whatever")),
        Some(Resolved::ById("{A}".into()))
    );
    assert_eq!(
        resolve(&present, &ep("{gone}", "Headset")),
        Some(Resolved::ByName("{B}".into()))
    );
    // Ambiguous or unknown names don't match.
    assert_eq!(resolve(&present, &ep("{gone}", "Monitor")), None);
    assert_eq!(resolve(&present, &ep("{gone}", "")), None);
    assert_eq!(resolve(&present, &ep("{gone}", "Nope")), None);
    // The order of the choices counts, not that of the devices.
    let choices = [ep("{gone}", ""), ep("{C}", ""), ep("{A}", "")];
    let ids: Vec<_> = available(&present, &choices)
        .map(|(_, r)| r.id().to_owned())
        .collect();
    assert_eq!(ids, ["{C}", "{A}"]);
}
