use hedit::settings::{strip_comments, FormatSettings, Settings};

#[test]
fn save_hook_command_ids_round_trip_and_reject_ambiguous_namespaces() {
    let command = format!("{}.{}", "a".repeat(48), "b".repeat(48));
    let mut document = serde_json::json!({
        "extensions": {"save_hooks": {"plain-text": {
            "command": command,
            "approval": "0".repeat(32)
        }}}
    });
    let (settings, warnings) = Settings::parse(&document.to_string()).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(Settings::parse(&settings.to_json()).unwrap().0, settings);

    for command in [
        "formatter".into(),
        ".format".into(),
        "formatter.".into(),
        "formatter.extra.format".into(),
        "Formatter.format".into(),
        "formatter.förmat".into(),
        "formatter.format\n".into(),
        format!("{}.format", "a".repeat(49)),
        format!("formatter.{}", "a".repeat(49)),
    ] {
        document["extensions"]["save_hooks"]["plain-text"]["command"] =
            serde_json::Value::String(command);
        let error = Settings::parse(&document.to_string()).unwrap_err();
        assert!(
            error.contains("Invalid extension save hook settings"),
            "{error}"
        );
    }
}

#[test]
fn settings_accept_comments_trailing_commas_and_report_unknown_keys() {
    let text = r#"
        // Sublime-style comments
        {
            "font_size": 16, /* inline */
            "rulers": [80, 120,],
            "word_wrap": true,
            "url": "https://example.test/*not a comment*/ // still text",
            "tab_size": 2,
            "syntax_specific": { "python": { "translate_tabs_to_spaces": true, }, },
        }
    "#;
    let (settings, warnings) = Settings::parse(text).unwrap();
    assert_eq!(settings.font_size, 16.0);
    assert_eq!(settings.rulers, [80, 120]);
    assert!(settings.word_wrap);
    assert_eq!(settings.format.tab_size, Some(2));
    assert_eq!(
        settings.syntax_specific["python"].translate_tabs_to_spaces,
        Some(true)
    );
    assert_eq!(warnings, ["Unknown setting “url” is ignored."]);
    // Missing keys keep their defaults.
    assert!(settings.line_numbers);
    assert_eq!(settings.cuda_gdb_path, "cuda-gdb");
}

#[test]
fn comment_stripping_leaves_strings_alone() {
    let text = r#"{"a": "x // y", "b": "/* z */", "c": "q\"//", } // end"#;
    let value: serde_json::Value = serde_json::from_str(&strip_comments(text)).unwrap();
    assert_eq!(value["a"], "x // y");
    assert_eq!(value["b"], "/* z */");
    assert_eq!(value["c"], "q\"//");
}

#[test]
fn invalid_settings_are_rejected_with_the_key_name() {
    for (text, message) in [
        (r#"{"font_size": 99}"#, "font_size"),
        (r#"{"rulers": [0]}"#, "rulers"),
        (r#"{"wrap_width": 5000}"#, "wrap_width"),
        (r#"{"tab_size": 12}"#, "Indent size"),
        (r#"{"line_ending": "cr"}"#, "Line ending"),
        (
            r#"{"syntax_specific": {"rust": {"encoding": "nope"}}}"#,
            "syntax_specific.rust",
        ),
        (r#"{"word_wrap": "yes"}"#, "Invalid settings"),
        ("[]", "JSON object"),
    ] {
        let error = Settings::parse(text).unwrap_err();
        assert!(error.contains(message), "{text}: {error}");
    }
}

#[test]
fn settings_round_trip_through_a_commented_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/settings.json");
    let mut settings = Settings {
        font_size: 18.0,
        rulers: vec![72],
        ..Settings::default()
    };
    settings.format.trim_trailing_white_space_on_save = Some(true);
    settings.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("// hedit settings"));
    // Unset formatting keys are omitted rather than written as null.
    assert!(!text.contains("null"));
    assert!(!text.contains("tab_size"));
    assert_eq!(Settings::load(&path).unwrap(), (settings, vec![]));
}

#[test]
fn settings_cannot_save_a_file_larger_than_their_reload_limit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    let initial = Settings::default();
    initial.save(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    let oversized = Settings {
        added_words: vec!["word".into(); 120_000],
        ..initial.clone()
    };
    // Compact input fits the loader; pretty printing must not create an
    // unreadable settings file on the next automatic save.
    let compact = serde_json::to_string(&oversized).unwrap();
    assert!(compact.len() < hedit::settings::FILE_LIMIT as usize);
    assert!(oversized.to_json().len() > hedit::settings::FILE_LIMIT as usize);
    assert!(
        Settings::parse(&compact).is_err(),
        "accepted settings that cannot round-trip"
    );
    assert!(
        oversized.save(&path).is_err(),
        "published an unreadable settings file"
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(Settings::load(&path).unwrap().0, initial);
}

#[test]
fn custom_build_systems_load_without_a_false_unknown_setting_warning() {
    let (settings, warnings) = Settings::parse(
        r#"{
        "build_system": "Custom build",
        "build_systems": [{"name": "Custom build", "shell_cmd": "echo custom"}]
    }"#,
    )
    .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(settings.build_system, "Custom build");
    assert_eq!(settings.build_systems.len(), 1);
    assert_eq!(settings.build_systems[0].name, "Custom build");
    assert_eq!(settings.build_systems[0].shell_cmd, "echo custom");
    assert_eq!(
        Settings::parse(&settings.to_json()).unwrap(),
        (settings, vec![])
    );
}

#[test]
fn formatting_settings_map_to_editorconfig_rules() {
    let format = FormatSettings {
        tab_size: Some(2),
        translate_tabs_to_spaces: Some(false),
        trim_trailing_white_space_on_save: Some(true),
        ensure_newline_at_eof_on_save: Some(false),
        line_ending: Some("crlf".into()),
        encoding: Some("utf-8".into()),
    };
    let rules = format.to_formatting();
    assert_eq!(rules.indent_style.as_deref(), Some("tabs"));
    assert_eq!(rules.indent_size, Some(2));
    assert_eq!(rules.end_of_line.as_deref(), Some("crlf"));
    assert_eq!(rules.insert_final_newline, Some(false));
    assert_eq!(rules.trim_trailing_whitespace, Some(true));
    assert_eq!(rules.charset.as_deref(), Some("utf-8"));
    assert_eq!(FormatSettings::from_formatting(&rules), format);
    let mut settings = Settings {
        format: FormatSettings {
            tab_size: Some(4),
            ensure_newline_at_eof_on_save: Some(true),
            ..FormatSettings::default()
        },
        ..Settings::default()
    };
    settings.syntax_specific.insert("python".into(), format);
    let defaults = settings.defaults();
    let mut restored = Settings::default();
    restored.set_defaults(&defaults);
    assert_eq!(restored.format, settings.format);
    assert_eq!(restored.syntax_specific, settings.syntax_specific);
}

#[test]
fn fonts_are_found_by_family_name_preferring_the_regular_style() {
    let directory = tempfile::tempdir().unwrap();
    let nested = directory.path().join("truetype/jetbrains");
    std::fs::create_dir_all(&nested).unwrap();
    for name in [
        "JetBrainsMono-Bold.ttf",
        "JetBrainsMono-Italic.ttf",
        "JetBrainsMono-Regular.ttf",
        "JetBrainsMonoNL-Regular.ttf",
        "JetBrainsMono-Regular.txt",
    ] {
        std::fs::write(nested.join(name), "font").unwrap();
    }
    let dirs = [directory.path().to_owned()];
    let found = hedit::fonts::find("JetBrains Mono", &dirs).unwrap();
    assert_eq!(found.file_name().unwrap(), "JetBrainsMono-Regular.ttf");
    assert!(hedit::fonts::find("No Such Font", &dirs)
        .unwrap_err()
        .contains("No installed font"));
    // A file path is used as is.
    let path = nested.join("JetBrainsMono-Bold.ttf");
    assert_eq!(
        hedit::fonts::find(path.to_str().unwrap(), &dirs).unwrap(),
        path
    );
    assert!(Settings::parse(r#"{"caret_width": 9}"#)
        .unwrap_err()
        .contains("caret_width"));
    assert!(Settings::parse(r#"{"line_padding": -1}"#)
        .unwrap_err()
        .contains("line_padding"));
}

#[test]
#[ignore = "depends on fonts installed on this machine"]
fn installed_font_lookup() {
    for name in ["JetBrains Mono", "DejaVu Sans Mono", "Noto Sans Mono"] {
        println!(
            "{name}: {:?}",
            hedit::fonts::find(name, &hedit::fonts::font_dirs())
        );
    }
}

#[test]
fn retired_keys_load_without_warnings() {
    let (_, warnings) =
        hedit::settings::Settings::parse("{\"update_with_github_cli\": true}").unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn font_families_parse_from_fontconfig_with_scripts() {
    let output = "DejaVu Sans Mono,DejaVu Sans Mono Book|100|/f/DejaVuSansMono.ttf|aa|ar|ru|he\n\
                  DejaVu Sans Mono|100|/f/DejaVuSansMono-Bold.ttf|en\n\
                  Noto Sans CJK JP,Noto Sans CJK JP Regular|90|/f/NotoSansCJK.ttc|ja|zh-cn|ko|en\n\
                  Amiri||/f/Amiri-Regular.otf|ar|en\n\
                  Web Only||/f/web.woff2|en\n\
                  .Hidden||/f/hidden.ttf|en\n";
    let families = hedit::fonts::parse_fc_list(output);
    let names: Vec<_> = families.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        ["DejaVu Sans Mono", "Noto Sans CJK JP", "Amiri"],
        "monospace first"
    );
    assert_eq!(families[0].scripts, ["Arabic", "Hebrew", "Cyrillic"]);
    assert_eq!(families[1].scripts, ["CJK"]);
    assert!(families[1].monospace && !families[2].monospace);
    // The regular, readable face is chosen from a family's files.
    let faces =
        "/f/Open-Bold.woff|0|Bold\n/f/Open-Bold.otf|0|Bold\n/f/Open-Regular.otf|0|Regular\n";
    assert_eq!(
        hedit::fonts::pick_face(faces),
        Some(("/f/Open-Regular.otf".into(), 0))
    );
    assert_eq!(
        hedit::fonts::pick_face("/f/a.ttc|2|Regular,Normal\n"),
        Some(("/f/a.ttc".into(), 2))
    );
    assert_eq!(hedit::fonts::pick_face("/f/a.woff|0|Regular\n"), None);
    // Other weights list "Regular" as an alias; the regular face still wins.
    let faces = "/f/Mono-Black.ttf|0|Black,Regular\n/f/Mono-Thin.ttf|0|Thin,Regular\n/f/Mono-Regular.ttf|0|Regular\n";
    assert_eq!(
        hedit::fonts::pick_face(faces),
        Some(("/f/Mono-Regular.ttf".into(), 0))
    );
}

#[test]
fn installed_fonts_list_and_load_with_their_face() {
    let families = hedit::fonts::families();
    // Machines without fonts list nothing; then there is nothing to load.
    let Some(family) = families.first() else {
        return;
    };
    let (bytes, _) = hedit::fonts::load(&family.name).unwrap();
    assert!(!bytes.is_empty());
    assert!(hedit::fonts::load("No Such Font Family").is_err());
}

#[test]
fn terminal_appearance_is_optional_roundtrips_and_validates_colors_and_font_size() {
    use hedit::{
        settings::{TerminalColors, TerminalFont},
        theme::{Rgb, Theme},
    };
    let (legacy, warnings) = Settings::parse(r#"{"font_size": 18}"#).unwrap();
    assert!(warnings.is_empty());
    assert!(legacy.terminal_font.is_none() && legacy.terminal_colors.is_none());
    assert!(!legacy.to_json().contains("terminal_font"));
    assert!(!legacy.to_json().contains("terminal_colors"));
    let settings = Settings {
        terminal_font: Some(TerminalFont {
            face: "Example Mono".into(),
            size: 22.0,
        }),
        terminal_colors: Some(TerminalColors {
            foreground: Rgb::new(210, 220, 230),
            ansi: Some([Rgb::new(10, 20, 30); 16]),
            ..TerminalColors::from_theme(&Theme::default())
        }),
        ..legacy
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file).unwrap(), (settings, vec![]));
    for input in [
        r#"{"terminal_font":{"size":7}}"#,
        r#"{"terminal_font":{"size":41}}"#,
        r#"{"terminal_font":{"face":"bad\nname"}}"#,
        r#"{"terminal_colors":{"foreground":"wrong"}}"#,
        r##"{"terminal_colors":{"ansi":["#000000"]}}"##,
    ] {
        assert!(Settings::parse(input).is_err(), "{input}");
    }
}
#[test]
fn settings_accept_a_utf8_signature_before_comments() {
    let (settings, _) =
        hedit::settings::Settings::parse("\u{feff}// edited elsewhere\n{\"font_size\": 18}")
            .unwrap();
    assert_eq!(settings.font_size, 18.0);
}

#[test]
fn settings_report_an_unterminated_block_comment() {
    assert!(hedit::settings::Settings::parse("{\"font_size\": 18} /* pending edit").is_err());
}

#[test]
fn settings_reject_comma_before_the_first_property_or_array_value() {
    for text in ["{,}", r#"{"rulers": [,]}"#] {
        assert!(hedit::settings::Settings::parse(text).is_err(), "{text}");
    }
}

#[test]
fn saving_settings_to_a_basename_prepares_and_syncs_the_current_directory() {
    let temporary = tempfile::Builder::new()
        .prefix("settings-regression-")
        .tempfile_in(".")
        .unwrap()
        .into_temp_path();
    let basename = std::path::Path::new(temporary.file_name().unwrap());
    let settings = hedit::settings::Settings {
        font_size: 18.0,
        ..Default::default()
    };
    settings.save(basename).unwrap();
    assert_eq!(Settings::load(basename).unwrap(), (settings, vec![]));
}
#[test]
fn a_relative_font_path_is_opened_as_a_file() {
    let path = std::path::Path::new("assets/fonts/NotoSans-Regular.ttf");
    let (font, index) = hedit::fonts::load(path.to_str().unwrap()).unwrap();
    assert_eq!(font, std::fs::read(path).unwrap());
    assert_eq!(index, 0);
}

#[test]
fn font_filename_fallback_does_not_confuse_families_that_share_a_prefix() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("Interstellar.ttf"), "fixture").unwrap();
    std::fs::write(directory.path().join("Interstellar-Regular.ttf"), "fixture").unwrap();
    let paths = [directory.path().to_owned()];
    assert!(hedit::fonts::find("Inter", &paths).is_err());
    let upright = directory.path().join("Inter-Semilight.ttf");
    std::fs::write(&upright, "fixture").unwrap();
    assert_eq!(hedit::fonts::find("Inter", &paths).unwrap(), upright);
}

#[test]
fn font_picker_recognizes_traditional_chinese_language_tags() {
    let fonts = hedit::fonts::parse_fc_list("Taiwan|90|/test/font.otf|zh-tw|zh-hk");
    assert_eq!(fonts[0].scripts, ["CJK"]);
}

#[test]
fn fontconfig_face_path_can_contain_a_pipe() {
    let result = hedit::fonts::pick_face("/test/Font|Draft.ttf|2|Regular");
    assert_eq!(result, Some(("/test/Font|Draft.ttf".into(), 2)));
}

#[test]
fn malformed_fontconfig_face_index_does_not_choose_face_zero() {
    let result = hedit::fonts::pick_face("/test/a.ttc|unknown|Regular\n/test/b.ttc|3|Book");
    assert_eq!(result, Some(("/test/b.ttc".into(), 3)));
}
