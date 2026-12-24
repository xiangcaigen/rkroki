use rkroki::{Engine, Format, render_with_options};

fn svg(text: &str, reference: bool) -> String {
    String::from_utf8(
        render_with_options(Engine::Plantuml, text, Format::Svg, None, reference).unwrap(),
    )
    .unwrap()
}

fn label_y(svg: &str, label: &str) -> f64 {
    let before = svg.split_once(&format!(">{label}</text>")).unwrap().0;
    before
        .rsplit_once("<text ")
        .unwrap()
        .1
        .split_once(" y=\"")
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0
        .parse()
        .unwrap()
}

fn canvas_height(out: &str) -> f64 {
    out.split_once("viewBox=\"")
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0
        .split_whitespace()
        .last()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn component_ports_clear_the_title_and_stay_on_canvas() {
    for reference in [false, true] {
        for (title, port) in [("c1", "p1"), ("c2", "p2"), ("中文组件", "输入端口")] {
            let mut input = include_str!("../examples/ports.puml").to_string();
            if !title.is_ascii() {
                input = input.replace("c1", title).replace("p1", port);
            }
            let out = svg(&input, reference);
            let y = label_y(&out, port);
            let h = canvas_height(&out);
            let delta = (label_y(&out, title) - y).abs();
            assert!(
                delta >= 14.0,
                "{title}/{port}: baselines only {delta} px apart"
            );
            assert!(y >= 12.0 && y + 3.0 <= h, "{port}: y={y} height={h}");
        }
    }
}

const SHARED_ROW: &str = "@startgantt
Project starts 2020-05-29
projectscale weekly
[TASK1] as [T1] starts on 2020-05-29 and ends on 2020-06-30
[Milestone 1] as [M1] happens 2020-06-30
[M1] displays on same row as [T1]
@endgantt";

#[test]
fn shared_gantt_bars_get_separate_table_lines() {
    for next in ["", "[Next] lasts 2 days"] {
        let out = svg(
            &SHARED_ROW.replace("@endgantt", &format!("{next}\n@endgantt")),
            false,
        );
        assert!((label_y(&out, "TASK1") - label_y(&out, "Milestone 1")).abs() < 1.);
        let last = label_y(&out, "1 day");
        assert!(
            last - label_y(&out, "33 days") >= 10.,
            "duration labels overlap"
        );
        if next.is_empty() {
            assert!(last + 3. <= canvas_height(&out), "last duration clipped");
        } else {
            assert!(label_y(&out, "2 days") - last >= 10., "next row too close");
        }
    }
}

#[test]
fn circular_gantt_row_is_rejected() {
    let source = SHARED_ROW.replace("@endgantt", "[T1] displays on same row as [M1]\n@endgantt");
    let err = render_with_options(Engine::Plantuml, &source, Format::Svg, None, false).unwrap_err();
    assert!(
        err.to_string().contains("Circular task row reference"),
        "{err}"
    );
}

#[test]
fn aligned_port_route_passes_outside_the_receiving_title() {
    for reference in [false, true] {
        let out = svg(include_str!("../examples/ports.puml"), reference);
        let title_y = label_y(&out, "c2");
        let frame = out.split_once("data-qualified-name=\"c2\"").unwrap().1;
        let left: f64 = frame
            .split_once(" x=\"")
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0
            .parse()
            .unwrap();
        let path = out
            .split_once("class=\"link\"")
            .unwrap()
            .1
            .split_once("<path d=\"M")
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0;
        let points: Vec<(f64, f64)> = path
            .split_whitespace()
            .map(|p| {
                let (x, y) = p.trim_start_matches('C').split_once(',').unwrap();
                (x.parse().unwrap(), y.parse().unwrap())
            })
            .collect();
        // Sample the rendered cubics, not the control polygon.
        let mut crossed = false;
        for seg in points.windows(4).step_by(3) {
            for i in 0..=100 {
                let t = f64::from(i) / 100.;
                let s = 1. - t;
                let weights = [s * s * s, 3. * s * s * t, 3. * s * t * t, t * t * t];
                let (x, y) = seg
                    .iter()
                    .zip(weights)
                    .fold((0., 0.), |(a, b), ((u, v), w)| (a + u * w, b + v * w));
                if (title_y - 12. ..=title_y + 2.).contains(&y) {
                    crossed = true;
                    assert!(x < left, "route enters receiving frame at {x},{y}");
                }
            }
        }
        assert!(crossed);
    }
}

#[test]
fn nested_states_keep_children_and_transitions() {
    let out = svg(
        "state A.x\nstate A.y.foo\nstate B.z\n[*] -> x\nA -> B\ny --> [*]",
        false,
    );
    assert_eq!(out.matches("class=\"link\"").count(), 3);
    for name in ["A.x", "A.y.foo", "B.z"] {
        assert_eq!(
            out.matches(&format!("data-qualified-name=\"{name}\""))
                .count(),
            1
        );
    }
    assert!(label_y(&out, "foo") > label_y(&out, "y"));
}

#[test]
fn notes_keep_macros_and_inline_styles_local() {
    let out = svg(
        r#"@startuml
!$label = "MacroValue"
Alice -> Bob: $label
note right
' ignored comment
**BoldWord**
PlainWord
end note
@enduml"#,
        false,
    );
    assert!(out.contains(">MacroValue</text>"));
    assert!(!out.contains("ignored comment"));
    for (name, bold) in [("BoldWord", true), ("PlainWord", false)] {
        let tag = out
            .split_once(&format!(">{name}</text>"))
            .unwrap()
            .0
            .rsplit_once("<text ")
            .unwrap()
            .1;
        assert_eq!(tag.contains("font-weight=\"700\""), bold);
    }
}
