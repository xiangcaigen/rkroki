use base64::{Engine, engine::general_purpose::URL_SAFE};
use flate2::{Compression, write::ZlibEncoder};
use rkroki::{Error, Format, MAX_SOURCE, decode, encode, render};
use std::io::Write;

#[test]
fn kroki_python_vector_and_utf8() {
    // base64.urlsafe_b64encode(zlib.compress(b'Alice -> Bob: hello\n', 9))
    let code = "eNpzzMlMTlXQtVNwyk-yUshIzcnJ5wIAQAAGFQ==";
    for data in [code, code.trim_end_matches('=')] {
        assert_eq!(decode(data).unwrap(), "Alice -> Bob: hello\n");
    }
    let text = include_str!("../examples/sequence.puml");
    assert_eq!(decode(&encode(text).unwrap()).unwrap(), text);
}

#[test]
fn invalid_or_excessive_compressed_input() {
    let mut compressed = URL_SAFE.decode(encode("a").unwrap()).unwrap();
    compressed.pop();
    assert!(decode(&URL_SAFE.encode(compressed)).is_err());
    assert!(decode("$$$$").is_err());
    let mut stream = ZlibEncoder::new(Vec::new(), Compression::fast());
    stream.write_all(&vec![b'a'; MAX_SOURCE + 1]).unwrap();
    assert!(matches!(
        decode(&URL_SAFE.encode(stream.finish().unwrap())),
        Err(Error::Limit(_))
    ));
}

#[test]
fn diagram_families_have_content() {
    for (source, label) in [
        (include_str!("../examples/sequence.puml"), "查询订单"),
        (include_str!("../examples/class.puml"), "Order"),
        (include_str!("../examples/activity.puml"), "Receive request"),
        ("[*] --> Ready\nReady --> Done\nDone --> [*]", "Ready"),
        ("@startmindmap\n* Root\n** Child\n@endmindmap", "Child"),
    ] {
        let svg = String::from_utf8(render(source, Format::Svg).unwrap()).unwrap();
        assert!(
            svg.starts_with("<svg") && svg.contains(label),
            "{label} missing"
        );
    }
}

#[test]
fn png_canvas_respects_background() {
    for (prefix, alpha) in [("", 255), ("skinparam backgroundColor transparent\n", 0)] {
        let data = render(&format!("{prefix}Alice -> Bob: test"), Format::Png).unwrap();
        let image = resvg::tiny_skia::Pixmap::decode_png(&data).unwrap();
        assert_eq!(image.pixel(0, 0).unwrap().alpha(), alpha);
        assert!(
            image
                .pixels()
                .iter()
                .any(|p| p.alpha() == 255 && p.red() < 100)
        );
    }
}

#[test]
fn invalid_diagrams_do_not_produce_images() {
    for text in [
        "",
        "@startuml\nA -> B",
        "@startuml\nA -> B\n@enduml\n@startuml\nB -> C\n@enduml",
        "this is invalid syntax @@@",
    ] {
        assert!(render(text, Format::Svg).is_err());
    }
}
