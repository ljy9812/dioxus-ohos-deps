//! Host unit tests for the pure OHOS conversion layer (`ohos_pure.rs`).
//!
//! Split into a sibling module file to keep both files under the D11
//! per-file line budget.

use super::*;

fn base(id: &str, item_type: &str, text: &str) -> OhosMenuItem {
    OhosMenuItem {
        id: id.to_string(),
        item_type: item_type.to_string(),
        text: (!text.is_empty()).then(|| text.to_string()),
        enabled: Some(true),
        accelerator: None,
        accelerator_display_only: None,
        predefined_type: None,
        checked: None,
        icon: None,
        native_icon: None,
        submenu_items: None,
        about_metadata: None,
    }
}
fn regular(id: &str, text: &str) -> OhosMenuItem {
    base(id, "item", text)
}
fn check_item(id: &str, text: &str, checked: bool) -> OhosMenuItem {
    let mut item = base(id, "check", text);
    item.checked = Some(checked);
    item
}
fn submenu(id: &str, text: &str, children: Vec<OhosMenuItem>) -> OhosMenuItem {
    let mut item = base(id, "submenu", text);
    item.submenu_items = Some(children);
    item
}
fn predefined(id: &str, predefined_type: &str) -> OhosMenuItem {
    let mut item = base(id, "predefined", "");
    item.predefined_type = Some(predefined_type.to_string());
    item
}
fn separator(id: &str) -> OhosMenuItem {
    predefined(id, "separator")
}
fn quick() -> PureQuickOperation {
    PureQuickOperation {
        ability_name: String::new(),
        title: String::new(),
        height: 200,
        module_name: None,
        loading_status: None,
    }
}
fn encode_png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
    }
    out
}
fn assert_invalid_icon<T: std::fmt::Debug>(result: Result<T, TrayOhosError>) {
    assert!(matches!(result, Err(TrayOhosError::InvalidIcon(_))));
}
fn assert_invalid_argument<T: std::fmt::Debug>(result: Result<T, TrayOhosError>) {
    assert!(matches!(result, Err(TrayOhosError::InvalidArgument(_))));
}

#[test]
fn tray_ohos_error_variants_display_prefixes() {
    let cases = [
        (
            TrayOhosError::NotSupported("x".into()),
            "operation not supported on OpenHarmony: x",
        ),
        (TrayOhosError::InvalidIcon("x".into()), "invalid icon: x"),
        (
            TrayOhosError::InvalidArgument("x".into()),
            "invalid argument: x",
        ),
        (
            TrayOhosError::BridgeUnavailable("x".into()),
            "status bar bridge unavailable: x",
        ),
        (
            TrayOhosError::BridgeCallFailed("x".into()),
            "status bar bridge call failed: x",
        ),
        (
            TrayOhosError::ChannelClosed("x".into()),
            "status bar bridge channel closed: x",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn template_icon_maps_white_and_black_monochrome() {
    let rgba = vec![
        10, 20, 30, 255, 40, 50, 60, 100, 70, 80, 90, 128, 0, 0, 0, 0,
    ];
    let icon = status_bar_icon_from_rgba(&rgba, 2, 2, true).unwrap();
    assert_eq!(icon.size, 2);
    let white: Vec<u8> = [255u8, 255, 255, 255, 0, 0, 0, 0]
        .iter()
        .cycle()
        .take(16)
        .copied()
        .collect();
    let black: Vec<u8> = [0u8, 0, 0, 255, 0, 0, 0, 0]
        .iter()
        .cycle()
        .take(16)
        .copied()
        .collect();
    assert_eq!(icon.white, Some(white));
    assert_eq!(icon.black, Some(black));
}

#[test]
fn non_template_icon_maps_same_rgba_to_both() {
    let rgba: Vec<u8> = (0..16).map(|i| (i * 11) as u8).collect();
    let icon = status_bar_icon_from_rgba(&rgba, 2, 2, false).unwrap();
    assert_eq!(icon.size, 2);
    assert_eq!(icon.white, Some(rgba.clone()));
    assert_eq!(icon.black, Some(rgba));
}

#[test]
fn icon_size_is_min_edge_capped_at_256() {
    let big = vec![255u8; 300 * 300 * 4];
    let icon = status_bar_icon_from_rgba(&big, 300, 300, false).unwrap();
    assert_eq!(icon.size, 256);
    assert_eq!(icon.white.as_ref().map(Vec::len), Some(256 * 256 * 4));
    assert_eq!(icon.black.as_ref().map(Vec::len), Some(256 * 256 * 4));
    let rect = vec![255u8; 48 * 32 * 4];
    let icon = status_bar_icon_from_rgba(&rect, 48, 32, false).unwrap();
    assert_eq!(icon.size, 32);
    assert_eq!(icon.white.as_ref().map(Vec::len), Some(32 * 32 * 4));
    let row = [
        10u8, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255, 40, 40, 40, 255,
    ];
    let mut wide = Vec::new();
    wide.extend_from_slice(&row);
    wide.extend_from_slice(&row);
    let icon = status_bar_icon_from_rgba(&wide, 4, 2, false).unwrap();
    assert_eq!(icon.size, 2);
    assert_eq!(
        icon.white,
        Some(vec![
            10, 10, 10, 255, 30, 30, 30, 255, 10, 10, 10, 255, 30, 30, 30, 255
        ])
    );
}

#[test]
fn invalid_rgba_rejected_as_invalid_icon() {
    assert_invalid_icon(status_bar_icon_from_rgba(&[0u8; 15], 2, 2, false));
    assert_invalid_icon(status_bar_icon_from_rgba(&[0u8; 16], 0, 2, false));
    assert_invalid_icon(status_bar_icon_from_rgba(&[0u8; 16], 2, 0, true));
    assert_invalid_icon(status_bar_icon_from_rgba(&[], u32::MAX, u32::MAX, false));
}

#[test]
fn build_add_request_rejects_missing_or_zero_size_icon() {
    let no_icon = PureStatusBarIcon {
        white: None,
        black: None,
        size: 24,
    };
    let err = build_add_request(&no_icon, quick(), None, None).unwrap_err();
    assert_eq!(
        err.to_string(),
        "invalid icon: add: no valid icon data provided"
    );
    let empty_white = PureStatusBarIcon {
        white: Some(Vec::new()),
        black: None,
        size: 24,
    };
    assert_invalid_icon(build_add_request(&empty_white, quick(), None, None));
    let zero_size = PureStatusBarIcon {
        white: Some(vec![1, 2, 3, 4]),
        black: None,
        size: 0,
    };
    let err = build_add_request(&zero_size, quick(), None, None).unwrap_err();
    assert_eq!(err.to_string(), "invalid icon: icon size must be non-zero");
    let valid = PureStatusBarIcon {
        white: Some(vec![1, 2, 3, 4]),
        black: None,
        size: 2,
    };
    let request = build_add_request(&valid, quick(), None, None).unwrap();
    assert_eq!(request.white_icon, Some(vec![1, 2, 3, 4]));
    assert_eq!(request.black_icon, None);
    assert_eq!(request.icon_size, 2);
    assert_eq!(build_icon_update(&valid), Ok(valid.clone()));
    assert_invalid_icon(build_icon_update(&PureStatusBarIcon::default()));
    assert_invalid_icon(build_icon_update(&zero_size));
}

#[test]
fn hover_tips_utf16_boundary() {
    assert!(validate_hover_tips("").is_ok());
    assert!(validate_hover_tips(&"a".repeat(128)).is_ok());
    let err = validate_hover_tips(&"a".repeat(129)).unwrap_err();
    assert_eq!(
        err.to_string(),
        "invalid argument: hover tips exceed 128 UTF-16 code units"
    );
    assert!(validate_hover_tips(&"😀".repeat(64)).is_ok());
    assert_invalid_argument(validate_hover_tips(&"😀".repeat(65)));
}

#[test]
fn strip_mnemonics_handles_single_and_double_ampersand() {
    assert_eq!(strip_mnemonics("&File"), "File");
    assert_eq!(strip_mnemonics("Save && Exit"), "Save & Exit");
    assert_eq!(strip_mnemonics("A & B"), "A  B");
    assert_eq!(strip_mnemonics(""), "");
    assert_eq!(strip_mnemonics("NoAmpersands"), "NoAmpersands");
    assert_eq!(strip_mnemonics("&&&"), "&");
}

#[test]
fn split_menu_groups_splits_at_separators() {
    let items = vec![
        regular("a", "A"),
        separator("sep1"),
        regular("b", "B"),
        regular("c", "C"),
        separator("sep2"),
        separator("sep3"),
        regular("d", "D"),
        separator("sep4"),
    ];
    let groups = split_menu_groups(items);
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0][0].title, "A");
    let second: Vec<&str> = groups[1].iter().map(|item| item.title.as_str()).collect();
    assert_eq!(second, vec!["B", "C"]);
    assert_eq!(groups[2][0].title, "D");
    let raw_separator = base("raw_sep", "separator", "");
    let leading = split_menu_groups(vec![raw_separator, regular("x", "X")]);
    assert_eq!(leading.len(), 1);
    assert_eq!(leading[0][0].title, "X");
    let predefined_sep = split_menu_groups(vec![
        regular("x", "X"),
        predefined("ps", "separator"),
        regular("y", "Y"),
    ]);
    assert_eq!(predefined_sep.len(), 2);
}

#[test]
fn split_menu_groups_empty_and_only_separators() {
    assert!(split_menu_groups(Vec::new()).is_empty());
    assert!(split_menu_groups(vec![separator("a"), separator("b")]).is_empty());
}

#[test]
fn remap_menu_codes_assigns_sequential_indices() {
    let mut groups = vec![
        vec![
            menu_item_to_status_bar_item(regular("a", "A")),
            menu_item_to_status_bar_item(submenu(
                "s",
                "S",
                vec![regular("c1", "C1"), regular("c2", "C2")],
            )),
        ],
        vec![menu_item_to_status_bar_item(regular("b", "B"))],
    ];
    let flat_ids = remap_menu_codes_to_indices(&mut groups);
    assert_eq!(flat_ids, vec!["a", "c1", "c2", "b"]);
    assert_eq!(groups[0][0].menu_code.as_deref(), Some("0"));
    let action_code = groups[0][0]
        .menu_action
        .as_ref()
        .and_then(|action| action.menu_code.as_deref());
    assert_eq!(action_code, Some("0"));
    assert_eq!(groups[0][1].menu_code, None);
    let sub_items = groups[0][1].sub_menu.as_ref().unwrap();
    assert_eq!(sub_items[0].menu_code.as_deref(), Some("1"));
    assert_eq!(sub_items[0].menu_action.menu_code.as_deref(), Some("1"));
    assert_eq!(sub_items[1].menu_code.as_deref(), Some("2"));
    assert_eq!(sub_items[1].menu_action.menu_code.as_deref(), Some("2"));
    assert_eq!(groups[1][0].menu_code.as_deref(), Some("3"));
    let mut duplicates = vec![vec![
        menu_item_to_status_bar_item(regular("dup", "D1")),
        menu_item_to_status_bar_item(regular("dup", "D2")),
    ]];
    let flat_dup = remap_menu_codes_to_indices(&mut duplicates);
    assert_eq!(flat_dup, vec!["dup", "dup"]);
    assert_eq!(duplicates[0][0].menu_code.as_deref(), Some("0"));
    assert_eq!(duplicates[0][1].menu_code.as_deref(), Some("1"));
    let mut empty: Vec<Vec<PureStatusBarMenuItem>> = Vec::new();
    assert!(remap_menu_codes_to_indices(&mut empty).is_empty());
}

#[test]
fn nested_submenu_degrades_to_leaf() {
    let inner = submenu("inner", "&Inner", vec![regular("deep", "Deep")]);
    let outer = submenu("outer", "&Outer", vec![inner, regular("leaf", "&Leaf")]);
    assert!(menu_has_nested_submenu(std::slice::from_ref(&outer)));
    let normal = submenu("n", "N", vec![regular("x", "X")]);
    assert!(!menu_has_nested_submenu(&[normal]));
    assert!(!menu_has_nested_submenu(&[regular("r", "R")]));
    let converted = menu_item_to_status_bar_item(outer);
    assert_eq!(converted.title, "Outer");
    assert!(converted.menu_code.is_none());
    assert!(converted.menu_action.is_none());
    assert!(converted.options.is_none());
    let sub_items = converted.sub_menu.unwrap();
    assert_eq!(sub_items.len(), 2);
    assert_eq!(sub_items[0].sub_title, "Inner");
    assert_eq!(sub_items[0].menu_code.as_deref(), Some("inner"));
    assert_eq!(sub_items[0].menu_action.menu_code.as_deref(), Some("inner"));
    assert_eq!(sub_items[0].menu_action.notify_only, Some(true));
    assert_eq!(sub_items[0].menu_action.ability_name, "");
    assert_eq!(sub_items[0].menu_action.module_name, None);
    assert!(sub_items[0].options.is_none());
    assert_eq!(sub_items[1].sub_title, "Leaf");
    assert_eq!(sub_items[1].menu_code.as_deref(), Some("leaf"));
    assert!(sub_items.iter().all(|sub| sub.sub_title != "Deep"));
}

#[test]
fn disabled_items_detected() {
    assert!(!menu_has_disabled_items(&[regular("a", "A")]));
    let mut disabled = regular("d", "D");
    disabled.enabled = Some(false);
    assert!(menu_has_disabled_items(std::slice::from_ref(&disabled)));
    let mut disabled_sep = separator("s");
    disabled_sep.enabled = Some(false);
    assert!(!menu_has_disabled_items(&[disabled_sep]));
    let mut disabled_child = regular("c", "C");
    disabled_child.enabled = Some(false);
    let sub = submenu("sub", "Sub", vec![disabled_child]);
    assert!(menu_has_disabled_items(&[sub]));
    let mut disabled_predefined = predefined("p", "copy");
    disabled_predefined.enabled = Some(false);
    assert!(menu_has_disabled_items(&[disabled_predefined]));
}

#[test]
fn submenu_icon_png_decodes_to_rgba_options() {
    let rgba: Vec<u8> = (0..16).map(|i| (i + 1) as u8).collect();
    let rgba_png = encode_png(2, 2, png::ColorType::Rgba, &rgba);
    let mut icon_child = base("icon1", "icon", "Icon");
    icon_child.icon = Some(rgba_png.clone());
    let sub = submenu("sub", "Sub", vec![icon_child]);
    let mut sub_items = menu_item_to_status_bar_item(sub).sub_menu.unwrap();
    let options = sub_items.remove(0).options.unwrap();
    assert_eq!(options.selected, None);
    assert_eq!(options.icon_rgba, Some(rgba));
    assert_eq!(options.icon_width, Some(2));
    assert_eq!(options.icon_height, Some(2));
    let rgb = vec![1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let rgb_png = encode_png(2, 2, png::ColorType::Rgb, &rgb);
    let options = build_item_options("icon", None, Some(&rgb_png)).unwrap();
    let expanded = vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
    assert_eq!(options.icon_rgba, Some(expanded));
    assert_eq!(build_item_options("icon", None, Some(b"not a png")), None);
    assert_eq!(build_item_options("icon", None, None), None);
    assert_eq!(
        build_item_options("check", Some(true), None),
        Some(PureStatusBarMenuItemOptions {
            selected: Some(true),
            icon_rgba: None,
            icon_width: None,
            icon_height: None,
        })
    );
    assert_eq!(
        build_item_options("item", Some(true), Some(&rgba_png)),
        None
    );
    let gray_png = encode_png(1, 1, png::ColorType::Grayscale, &[128]);
    assert_invalid_icon(decode_png_to_rgba(&gray_png));
    assert_invalid_icon(decode_png_to_rgba(&[]));
}

#[test]
fn collect_menu_metadata_maps_predefined_and_about() {
    let meta = OhosAboutMetadata {
        name: Some("App".to_string()),
        version: Some("1.0".to_string()),
        short_version: None,
        authors: Some(vec!["A".to_string()]),
        comments: None,
        copyright: None,
        license: None,
        website: Some("https://example.com".to_string()),
    };
    let mut about = predefined("about1", "about");
    about.about_metadata = Some(meta.clone());
    let about_no_meta = predefined("about2", "about");
    let sub = submenu(
        "sub",
        "Sub",
        vec![predefined("paste1", "paste"), separator("sep")],
    );
    let items = vec![
        predefined("copy1", "copy"),
        separator("s"),
        about,
        about_no_meta,
        regular("r", "R"),
        sub,
    ];
    let (predefined_map, about_map) = collect_menu_metadata(&items);
    assert_eq!(
        predefined_map.get("copy1").map(String::as_str),
        Some("copy")
    );
    assert_eq!(
        predefined_map.get("paste1").map(String::as_str),
        Some("paste")
    );
    assert!(!predefined_map.contains_key("s"));
    assert!(!predefined_map.contains_key("sep"));
    assert_eq!(
        predefined_map.get("about1").map(String::as_str),
        Some("about")
    );
    assert_eq!(about_map.get("about1"), Some(&meta));
    assert!(!about_map.contains_key("about2"));
    assert!(!predefined_map.contains_key("r"));
}

#[test]
fn translate_menu_code_maps_index_or_falls_back() {
    let flat_ids = vec!["a".to_string(), "b".to_string()];
    assert_eq!(translate_menu_code("0", &flat_ids), "a");
    assert_eq!(translate_menu_code("1", &flat_ids), "b");
    assert_eq!(translate_menu_code("2", &flat_ids), "2");
    assert_eq!(translate_menu_code("abc", &flat_ids), "abc");
    assert_eq!(translate_menu_code("-1", &flat_ids), "-1");
    assert_eq!(translate_menu_code("", &flat_ids), "");
    assert_eq!(translate_menu_code("0", &[]), "0");
}

#[test]
fn predefined_action_kind_covers_all_strings() {
    let execute = [
        "minimize",
        "hide",
        "maximize",
        "close",
        "fullscreen",
        "about",
        "quit",
        "copy",
        "cut",
        "paste",
        "selectAll",
        "undo",
        "redo",
        "showAll",
        "bringAllToFront",
    ];
    for action in execute {
        assert_eq!(
            predefined_action_kind(action),
            PredefinedActionKind::Execute,
            "{action}"
        );
    }
    for action in ["hideOthers", "services"] {
        assert_eq!(
            predefined_action_kind(action),
            PredefinedActionKind::WarnNoOp,
            "{action}"
        );
    }
    for action in ["separator", "none", "unknown", ""] {
        assert_eq!(
            predefined_action_kind(action),
            PredefinedActionKind::Ignore,
            "{action}"
        );
    }
}

#[test]
fn build_add_request_maps_quick_operation_and_tips() {
    let default_quick = quick_operation_from_attrs(None, Some("MyApp"));
    assert_eq!(
        default_quick,
        PureQuickOperation {
            title: "MyApp".to_string(),
            ..quick()
        }
    );
    assert_eq!(
        quick_operation_from_attrs(None, Some("MyApp")).title,
        "MyApp"
    );
    assert_eq!(quick_operation_from_attrs(None, None).title, "");
    let cfg = QuickOperationConfig {
        title: String::new(),
        height: 300,
        ability_name: "Ext".to_string(),
        module_name: Some("entry".to_string()),
        loading_status: Some(true),
    };
    let fallback = quick_operation_from_attrs(Some(&cfg), Some("Fallback"));
    assert_eq!(fallback.ability_name, "Ext");
    assert_eq!(fallback.title, "Fallback");
    assert_eq!(fallback.height, 300);
    assert_eq!(fallback.module_name.as_deref(), Some("entry"));
    assert_eq!(fallback.loading_status, Some(true));
    let cfg_custom = QuickOperationConfig {
        title: "Custom".to_string(),
        ..cfg
    };
    assert_eq!(
        quick_operation_from_attrs(Some(&cfg_custom), Some("Fallback")).title,
        "Custom"
    );
    let icon = PureStatusBarIcon {
        white: Some(vec![1, 2, 3, 4]),
        black: Some(vec![5, 6, 7, 8]),
        size: 2,
    };
    let groups = Some(vec![vec![menu_item_to_status_bar_item(regular("a", "A"))]]);
    let request = build_add_request(
        &icon,
        quick_operation_from_attrs(None, Some("MyApp")),
        groups.clone(),
        Some(String::new()),
    )
    .unwrap();
    assert_eq!(request.white_icon, Some(vec![1, 2, 3, 4]));
    assert_eq!(request.black_icon, Some(vec![5, 6, 7, 8]));
    assert_eq!(request.icon_size, 2);
    assert_eq!(request.ability_name, "");
    assert_eq!(request.title, "MyApp");
    assert_eq!(request.height, 200);
    assert_eq!(request.module_name, None);
    assert_eq!(request.loading_status, None);
    assert_eq!(request.menu_groups, groups);
    assert_eq!(request.hover_tips, None);
    let with_tips = build_add_request(
        &icon,
        quick_operation_from_attrs(None, Some("MyApp")),
        None,
        Some("hi".to_string()),
    )
    .unwrap();
    assert_eq!(with_tips.hover_tips.as_deref(), Some("hi"));
    assert_eq!(with_tips.menu_groups, None);
    assert_invalid_argument(build_add_request(
        &icon,
        quick_operation_from_attrs(None, None),
        None,
        Some("a".repeat(129)),
    ));
}

#[test]
fn icon_click_maps_right_and_defaults_left() {
    assert_eq!(icon_click_button("leftClick"), MouseButton::Left);
    assert_eq!(icon_click_button("rightClick"), MouseButton::Right);
    assert_eq!(icon_click_button("middleClick"), MouseButton::Left);
    assert_eq!(icon_click_button(""), MouseButton::Left);
    assert_eq!(icon_click_button("rightclick"), MouseButton::Left);
    match tray_click_event(TrayIconId::new("main"), MouseButton::Right) {
        TrayIconEvent::Click {
            id,
            position,
            rect,
            button,
            button_state,
        } => {
            assert_eq!(id, TrayIconId::new("main"));
            assert_eq!(position, PhysicalPosition::new(0.0, 0.0));
            assert_eq!(rect, Rect::default());
            assert_eq!(button, MouseButton::Right);
            assert_eq!(button_state, MouseButtonState::Up);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn set_checked_in_groups_updates_matching_item() {
    let mut groups = vec![vec![
        menu_item_to_status_bar_item(check_item("a", "A", false)),
        menu_item_to_status_bar_item(check_item("b", "B", false)),
    ]];
    assert!(set_checked_in_groups(&mut groups, "a", true));
    assert_eq!(
        groups[0][0].options.as_ref().and_then(|o| o.selected),
        Some(true)
    );
    assert_eq!(
        groups[0][1].options.as_ref().and_then(|o| o.selected),
        Some(false)
    );
    assert!(!set_checked_in_groups(&mut groups, "x", true));
    let mut sub_groups = vec![vec![menu_item_to_status_bar_item(submenu(
        "sub",
        "Sub",
        vec![check_item("c", "C", false)],
    ))]];
    assert!(set_checked_in_groups(&mut sub_groups, "c", true));
    let sub_items = sub_groups[0][0].sub_menu.as_ref().unwrap();
    assert_eq!(
        sub_items[0].options.as_ref().and_then(|o| o.selected),
        Some(true)
    );
    let mut plain = vec![vec![menu_item_to_status_bar_item(regular("p", "P"))]];
    assert!(set_checked_in_groups(&mut plain, "p", true));
    assert_eq!(
        plain[0][0].options.as_ref().and_then(|o| o.selected),
        Some(true)
    );
}

#[test]
fn menu_items_map_titles_actions_and_options() {
    let converted = menu_item_to_status_bar_item(regular("open", "&Open"));
    assert_eq!(converted.title, "Open");
    assert_eq!(converted.menu_code.as_deref(), Some("open"));
    assert!(converted.sub_menu.is_none());
    let action = converted.menu_action.unwrap();
    assert_eq!(action.ability_name, "");
    assert_eq!(action.module_name, None);
    assert_eq!(action.menu_code.as_deref(), Some("open"));
    assert_eq!(action.notify_only, Some(true));
    assert!(converted.options.is_none());
    let checked = menu_item_to_status_bar_item(check_item("chk", "Check", true));
    assert_eq!(
        checked.options.as_ref().and_then(|o| o.selected),
        Some(true)
    );
    let copy = menu_item_to_status_bar_item(predefined("copy_id", "copy"));
    assert_eq!(copy.title, "");
    assert_eq!(copy.menu_code.as_deref(), Some("copy_id"));
}
