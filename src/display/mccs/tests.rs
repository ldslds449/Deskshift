use super::*;

const CAPABILITIES: &str = "(prot(monitor)type(lcd)model(EXAMPLE)cmds(01 02 03 07)vcp(02 04 10 12 14(04 05 08 0B) 16 18 1A 60(0F 11 12) 62 D6(01 04) DF)mccs_ver(2.2))";

#[test]
fn parses_capabilities() {
    assert_eq!(
        vcp_values(CAPABILITIES, VCP_INPUT_SOURCE),
        Some(vec![0x0F, 0x11, 0x12])
    );
    assert_eq!(
        vcp_values(CAPABILITIES, 0x14),
        Some(vec![0x04, 0x05, 0x08, 0x0B])
    );
    assert_eq!(vcp_values(CAPABILITIES, 0x10), Some(vec![]));
    assert_eq!(vcp_values(CAPABILITIES, 0xAA), None);
}

#[test]
fn tolerates_malformed_capabilities() {
    assert_eq!(vcp_values("garbage", 0x60), None);
    assert_eq!(vcp_values("vcp(60(0F 11", 0x60), Some(vec![0x0F, 0x11]));
    assert_eq!(
        vcp_values("VCP(10 60 ( 11 12 ) )", 0x60),
        Some(vec![0x11, 0x12])
    );
    assert_eq!(
        vcp_values("vcp(14(05 (x) 08) 60(1B))", 0x60),
        Some(vec![0x1B])
    );
}

#[test]
fn input_names() {
    assert_eq!(InputSource::parse("HDMI1"), Some(InputSource(0x11)));
    assert_eq!(InputSource::parse("hdmi-2"), Some(InputSource(0x12)));
    assert_eq!(InputSource::parse("DP1"), Some(InputSource(0x0F)));
    assert_eq!(InputSource::parse("DisplayPort-2"), Some(InputSource(0x10)));
    assert_eq!(InputSource::parse("0x1b"), Some(InputSource(0x1B)));
    assert_eq!(InputSource::parse("17"), Some(InputSource(0x11)));
    assert_eq!(InputSource::parse("usb"), None);
    assert_eq!(InputSource(0x1B).label(), "Input 0x1B");
}

#[test]
fn serde_roundtrip() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct T {
        a: InputSource,
        b: InputSource,
    }
    let t = T {
        a: InputSource(0x11),
        b: InputSource(0x1B),
    };
    let s = toml::to_string(&t).unwrap();
    assert!(s.contains("a = \"HDMI-1\""), "{s}");
    assert_eq!(toml::from_str::<T>(&s).unwrap(), t);
    assert_eq!(
        toml::from_str::<T>("a = \"dp1\"\nb = 27").unwrap().a,
        InputSource(0x0F)
    );
}
