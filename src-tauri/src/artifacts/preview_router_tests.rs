use super::{resolve_preview_language, viewer_only_type, ArtifactPreviewInput, ArtifactVersionRef};

#[test]
fn test_pop_out_uses_displayed_version_even_if_cache_has_advanced() {
    let cached = ArtifactPreviewInput {
        lang: "html".into(),
        input_str: "v2".into(),
        conversation_id: Some(7),
        artifact_key: Some("ledger".into()),
        version: Some(2),
        db_id: Some("new-db".into()),
        assistant_id: Some(22),
        source_window: Some("chat_ui".into()),
        ..Default::default()
    };
    let displayed = ArtifactVersionRef { conversation_id: 7, artifact_key: "ledger".into(), version: 1 };
    for cache in [Some(&cached), None] {
        let opened = ArtifactPreviewInput::for_pop_out(Some(displayed.clone()), cache).unwrap();
        assert_eq!(opened.conversation_id, Some(7));
        assert_eq!(opened.artifact_key.as_deref(), Some("ledger"));
        assert_eq!(opened.version, Some(1));
        assert!(opened.input_str.is_empty() && opened.db_id.is_none() && opened.assistant_id.is_none());
        assert!(opened.source_window.is_none());
    }
    let reopened = ArtifactPreviewInput::for_pop_out(None, Some(&cached)).unwrap();
    assert_eq!(reopened.version, Some(2));
}

#[test]
fn test_pop_out_keeps_unversioned_preview_content_and_bindings() {
    let cached = ArtifactPreviewInput {
        lang: "markdown".into(),
        input_str: "原文".into(),
        db_id: Some("notes".into()),
        assistant_id: Some(9),
        source_window: Some("sidebar".into()),
        ..Default::default()
    };
    let opened = ArtifactPreviewInput::for_pop_out(None, Some(&cached)).unwrap();
    assert_eq!(opened.lang, "markdown");
    assert_eq!(opened.input_str, "原文");
    assert_eq!(opened.db_id.as_deref(), Some("notes"));
    assert_eq!(opened.assistant_id, Some(9));
    assert!(opened.version.is_none() && opened.source_window.is_none());
    assert_eq!(cached.source_window.as_deref(), Some("sidebar"));
    assert!(ArtifactPreviewInput::for_pop_out(None, None).is_none());
}

#[test]
fn historical_native_scripts_are_sent_as_source_before_execution() {
    for lang in ["powershell", "applescript"] {
        assert_eq!(viewer_only_type(lang, false, true), Some(lang));
        assert_eq!(viewer_only_type(lang, true, true), Some(lang));
        assert_eq!(viewer_only_type(lang, false, false), None);
    }
    assert_eq!(viewer_only_type("html", true, true), Some("project"));
    assert_eq!(viewer_only_type("html", false, true), None);
}

#[test]
fn test_preview_language_xml_mxfile_uses_drawio() {
    for input in [
        "<mxGraphModel><root/></mxGraphModel>",
        "<mxfile><diagram /></mxfile>",
        "<mxfile host=\"app.diagrams.net\"><diagram /></mxfile>",
        "<mxfile/>",
        "\u{feff} \r\n<mxfile />",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mxfile />",
        "<!-- Draw.io diagram -->\n<mxfile />",
        "\u{feff}<?xml version=\"1.0\"?>\n<!-- exported -->\n<!-- diagram -->\n<mxfile />",
    ] {
        assert_eq!(resolve_preview_language("xml", input), "drawio", "{input}");
    }
}

#[test]
fn test_preview_language_xml_other_roots_keep_xml() {
    for input in [
        "",
        "<root />",
        "<mxfileBackup />",
        "<root><mxfile /></root>",
        "<!-- <mxfile /> --><root />",
        "<!-- first --><root><!-- second --><mxfile /></root>",
        "<!-- unfinished <mxfile />",
        "<?xml version=\"1.0\" <mxfile />",
        "<mxfile/other />",
        "<?xml version=\"1.0\"?><root><mxfile /></root>",
        "Text before <mxfile />",
        "&lt;mxfile&gt;",
        "<MXFILE />",
    ] {
        assert_eq!(resolve_preview_language("xml", input), "xml", "{input}");
    }
}

#[test]
fn test_preview_language_explicit_types_are_preserved() {
    for lang in ["drawio", "drawio:xml", "html", "svg", "markdown", "react"] {
        assert_eq!(resolve_preview_language(lang, "<mxfile />"), lang);
    }
}
