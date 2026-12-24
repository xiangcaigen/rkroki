use crate::Error;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub theme: Option<String>,
    #[serde(default)]
    pub skinparam: BTreeMap<String, String>,
}
impl Style {
    pub fn apply(self, source: String) -> Result<String, Error> {
        if self.theme.is_none() && self.skinparam.is_empty() {
            return Ok(source);
        }
        let mut insert = String::new();
        if let Some(theme) = self.theme {
            if !plantuml_core::tim::themes::THEMES
                .iter()
                .any(|(name, _)| *name == theme)
            {
                return Err(Error::Invalid("unknown theme".into()));
            }
            insert.push_str(&format!("!theme {theme}\n"));
        }
        for (key, value) in self.skinparam {
            if key.is_empty()
                || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                || value.is_empty()
                || value.contains(['\n', '\r', '{', '}'])
                || value.ends_with('\\')
            {
                return Err(Error::Invalid("invalid skinparam".into()));
            }
            insert.push_str(&format!("skinparam {key} {value}\n"));
        }
        let mut text = crate::diagram(&source)?.into_owned();
        let offset = text
            .find("@start")
            .and_then(|n| text[n..].find('\n').map(|m| n + m + 1))
            .ok_or(Error::Invalid("missing start directive".into()))?;
        text.insert_str(offset, &insert);
        Ok(text)
    }
}

// Use a consistent CJK fallback chain for browser previews and usvg. Keep the
// engine's measured widths, and allow explicit diagram fonts to take precedence.
pub fn typography(mut svg: String, source: &str) -> String {
    static FONT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?im)^\s*skinparam\s+defaultfontname\s+([^\r\n]+)").unwrap());
    // Do not compile the font directive regex on a plain CLI render.
    // The literal suffix has no non-ASCII simple case-fold equivalents.
    let has_font = source.split(['f', 'F']).skip(1).any(|tail| {
        tail.get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case("ontname"))
    });
    let preferred = has_font
        .then(|| FONT.captures(source))
        .flatten()
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().trim_matches('"'))
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || " -_,".contains(c)));
    if preferred.is_some() || !source.is_ascii() {
        let family = format!(
            "font-family=\"{}, PingFang SC, Hiragino Sans GB, Microsoft YaHei, Noto Sans CJK SC, sans-serif\"",
            preferred.unwrap_or("Arial")
        );
        svg = svg.replace("font-family=\"sans-serif\"", &family);
    }
    svg
}

pub fn diagnostic(message: &str, source: &str) -> String {
    fn escape(text: &str) -> String {
        text.chars()
            .filter(|c| !c.is_control())
            .take(90)
            .collect::<String>()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    let line = message.rsplit_once("line ").and_then(|(_, tail)| {
        tail.split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<usize>()
            .ok()
    });
    let offset = usize::from(source.lines().any(|l| l.trim_start().starts_with("@start")));
    let pos = line.map(|n| n.saturating_add(offset).max(1));
    let lines: Vec<_> = source.lines().collect();
    let mut context = String::new();
    let mut max_len = message.chars().count();
    let mut height = 88;
    let mut label = String::new();
    if let Some(n) = pos
        .map(|n| n + source.lines().take_while(|s| s.trim().is_empty()).count())
        .filter(|&n| n <= lines.len())
    {
        let col = 1 + lines[n - 1]
            .chars()
            .take_while(|c| c.is_whitespace())
            .count();
        label = format!("第 {n} 行，约第 {col} 列");
        for i in n.saturating_sub(1).max(1)..=(n + 1).min(lines.len()) {
            let line = lines[i - 1];
            max_len = max_len.max(line.chars().count());
            let (color, mark) = if i == n {
                ("#991b1b", "▶")
            } else {
                ("#52525b", " ")
            };
            context.push_str(&format!(r#"<text xml:space="preserve" x="18" y="{height}" font-size="14" fill="{color}">{mark} {i}  {}</text>"#,escape(line)));
            height += 23;
        }
    }
    let detail = message
        .split_once(" (line ")
        .map_or(message, |(start, _)| start);
    let width = (max_len.min(90) * 16 + 110).max(510);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><rect width="100%" height="100%" rx="10" fill="#fff1f2"/><g font-family="sans-serif" fill="#991b1b"><text x="18" y="30" font-size="17" font-weight="bold">图表语法错误　{label}</text><text x="18" y="58" font-size="15">{}</text>{context}</g></svg>"##,
        escape(detail)
    )
}

// For short, ambiguous UML inputs the engine can point at the first valid
// message. Probe a bounded number of single-line edits inside the worker.
pub(crate) fn locate(text: &str, err: plantuml_core::Error) -> Error {
    let msg = err.to_string();
    if msg == "Syntax Error? (line 1)"
        && text.len() < 4096
        && text.lines().count() <= 18
        && !text.contains('!')
    {
        let lines: Vec<_> = text.lines().collect();
        let mut candidate = lines.clone();
        for i in 1..lines.len().saturating_sub(1) {
            if lines[i].trim().is_empty() {
                continue;
            }
            candidate[i] = "";
            if plantuml_core::render(&candidate.join("\n")).is_ok() {
                return Error::Invalid(format!("Syntax Error? (line {i})"));
            }
            candidate[i] = lines[i];
        }
    }
    Error::Invalid(msg)
}
