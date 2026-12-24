use rkroki::{Engine, Format, render, render_with_options};

fn skip_without_cloud_archive(name: &str) -> bool {
    if std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/stdlib.zip")
        .is_file()
    {
        false
    } else {
        eprintln!("skipping {name}: assets/stdlib.zip not built; see README");
        true
    }
}

#[test]
fn bundled_imports_match_uncached_expansion_after_edits() {
    if skip_without_cloud_archive("bundled_imports_match_uncached_expansion_after_edits") {
        return;
    }
    let source = include_str!("../examples/cloud.puml");
    for text in [
        source.to_string(),
        source.replace(": sync", ": refresh"),
        source.replace("EC2(web", "!$AWS_DARK = true\nEC2(web"),
        source.replace("@startuml", "@startuml\n!$AWS_DARK = true"),
        source.replace("azure/AzureCommon", "Azure/AzureCommon"),
        source.to_string(),
    ] {
        // Local include mode explicitly bypasses the prelude snapshot.
        let direct = render_with_options(
            Engine::Plantuml,
            &text,
            Format::Svg,
            Some(std::env::current_dir().unwrap()),
            false,
        )
        .unwrap();
        assert_eq!(render(&text, Format::Svg).unwrap(), direct);
    }
    let broken = source.replace("AzureVirtualMachine>", "MissingService>");
    assert!(render(&broken, Format::Svg).is_err());
    assert!(render(source, Format::Svg).is_ok());
}

#[test]
fn styles_and_errors_stay_local_to_one_render() {
    let text = "actor Alice\nAlice -> Bob: 中文 **bold**\\nnext";
    let original = render(text, Format::Svg).unwrap();
    let styled = render(
        &format!("skinparam sequenceArrowColor #ab1234\n{text}"),
        Format::Svg,
    )
    .unwrap();
    assert_ne!(styled, original);
    assert!(
        String::from_utf8_lossy(&styled)
            .to_lowercase()
            .contains("#ab1234")
    );
    assert!(render("@startuml\nAlice -> Bob\n???\n@enduml", Format::Svg).is_err());
    render(include_str!("../examples/activity.puml"), Format::Svg).unwrap();
    render_with_options(Engine::Plantuml, text, Format::Svg, None, true).unwrap();
    assert_eq!(original, render(text, Format::Svg).unwrap());
}

#[test]
fn reuse_does_not_mix_participants_or_labels() {
    for n in 0..48 {
        let label = format!("订单编号{n:04}");
        let svg = String::from_utf8(
            render(
                &format!("database DB{n}\nClient -> DB{n}: {label}\nDB{n} --> Client: **完成**"),
                Format::Svg,
            )
            .unwrap(),
        )
        .unwrap();
        assert!(svg.contains(&label) && svg.contains("完成"));
        assert!(svg.contains(&format!(">DB{n}</text>")));
        if n > 0 {
            assert!(!svg.contains(&format!("订单编号{:04}", n - 1)));
        }
    }
}

#[test]
fn reused_activity_and_sequence_commands_keep_current_content() {
    for label in ["First", "Second", "First"] {
        for src in [
            format!("|Team|\nstart\n:Review\n{label};\n|Ops|\n:Deploy;\nstop"),
            format!("A -> B: begin\nnote right\n{label}\nend note\nA -> B: begin"),
            format!("!define VALUE {label}\nA -> B: VALUE"),
        ] {
            let svg = String::from_utf8(render(&src, Format::Svg).unwrap()).unwrap();
            assert!(svg.contains(label), "{src}");
            assert!(!svg.contains(if label == "First" { "Second" } else { "First" }));
        }
    }
}

#[test]
fn canvas_reuse_clears_all_pixels_across_sizes_and_alpha() {
    let small = "skinparam backgroundColor transparent\nA -> B: 中";
    let expected = render(small, Format::Png).unwrap();
    let larger = include_str!("../examples/sequence.puml");
    let opaque = render(larger, Format::Png).unwrap();
    assert_eq!(render(small, Format::Png).unwrap(), expected);
    assert_eq!(render(larger, Format::Png).unwrap(), opaque);
}

#[test]
fn font_cache_preserves_raster_across_diagrams() {
    let text = include_str!("../examples/sequence.puml");
    let before = render(text, Format::Png).unwrap();
    render(
        "skinparam defaultFontName Courier\nA -> B: text",
        Format::Png,
    )
    .unwrap();
    assert_eq!(before, render(text, Format::Png).unwrap());
}
