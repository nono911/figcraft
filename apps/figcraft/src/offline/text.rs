//! Conservative three-way merge for linked UTF-8 sources. Ambiguous edits go to review.
use serde_json::Value;

fn source(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok().filter(|s| !s.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r')))
}

fn json(base: Option<&Value>, mine: Option<&Value>, team: Option<&Value>) -> Option<Option<Value>> {
    if mine == team || team == base {
        return Some(mine.cloned());
    }
    if mine == base {
        return Some(team.cloned());
    }
    let (mine, team) = (mine?.as_object()?, team?.as_object()?);
    let base = match base {
        Some(v) => Some(v.as_object()?),
        None => None,
    };
    let mut merged = serde_json::Map::new();
    for key in mine.keys().chain(team.keys().filter(|k| !mine.contains_key(*k))) {
        if let Some(v) = json(base.and_then(|b| b.get(key)), mine.get(key), team.get(key))? {
            merged.insert(key.clone(), v);
        }
    }
    Some(Some(Value::Object(merged)))
}

// Keep whole identifiers and numbers together. Editing opposite ends of the same
// value must never turn it into a third value neither side entered.
fn tokens(s: &str) -> impl DoubleEndedIterator<Item = &str> {
    // Include decimal points, signs (also in exponents) and percentages alongside
    // alphabetic units. Treat ambiguous unspaced expressions conservatively.
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '$' | '.' | '+' | '%');
    s.split_inclusive(move |c| !word(c)).flat_map(move |part| {
        let end = part.char_indices().next_back().filter(|(_, c)| !word(*c)).map_or(part.len(), |(i, _)| i);
        [&part[..end], &part[end..]].into_iter().filter(|t| !t.is_empty())
    })
}

fn edit<'a>(base: &str, changed: &'a str) -> (usize, usize, &'a str) {
    let common = |(a, b): &(&str, &str)| a == b;
    let start: usize = tokens(base).zip(tokens(changed)).take_while(common).map(|(s, _)| s.len()).sum();
    let tail: usize = tokens(&base[start..]).rev().zip(tokens(&changed[start..]).rev()).take_while(common).map(|(s, _)| s.len()).sum();
    (start, base.len() - tail, &changed[start..changed.len() - tail])
}

fn combine(base: &str, mine: &str, team: &str) -> Option<String> {
    if mine == team || team == base {
        return Some(mine.to_owned());
    }
    if mine == base {
        return Some(team.to_owned());
    }
    let mut a = edit(base, mine);
    let mut b = edit(base, team);
    if b.0 < a.0 {
        std::mem::swap(&mut a, &mut b);
    }
    // Require an unchanged separator. Adjacent replacements and same-point insertions
    // can otherwise fuse two tokens or produce an arbitrary order.
    (a.1 < b.0).then(|| [&base[..a.0], a.2, &base[a.1..b.0], b.2, &base[b.1..]].concat())
}

pub(super) fn merge(path: &str, base: &[u8], mine: &[u8], team: &[u8]) -> Option<Vec<u8>> {
    let (base, mine, team) = (source(base)?, source(mine)?, source(team)?);
    if path.ends_with(".json") {
        let base = if base.is_empty() && path == ".figcraft-design-boards.json" { "{}" } else { base };
        let base: Value = serde_json::from_str(base).ok()?;
        let mine: Value = serde_json::from_str(mine).ok()?;
        let team: Value = serde_json::from_str(team).ok()?;
        if path == ".figcraft-design-boards.json" && !(base.is_object() && mine.is_object() && team.is_object()) {
            return None;
        }
        let merged = json(Some(&base), Some(&mine), Some(&team))??;
        return serde_json::to_vec(&merged).ok();
    }
    combine(base, mine, team).map(String::into_bytes)
}

pub(super) fn preview(base: &[u8], changed: &[u8]) -> String {
    let (Some(base), Some(changed)) = (source(base), source(changed)) else {
        return format!("Binary · {} bytes", changed.len());
    };
    if changed == base {
        return "Unchanged".into();
    }
    let (start, end, replacement) = edit(base, changed);
    let line = 1 + base[..start].bytes().filter(|b| *b == b'\n').count();
    let short = |s: &str| {
        let mut chars = s.chars();
        let text: String = chars.by_ref().take(54).collect();
        let suffix = if chars.next().is_some() { "…" } else { "" };
        format!("“{}”{suffix}", text.replace(['\n', '\r', '\t'], " "))
    };
    format!("Line {line} · {} → {}", short(&base[start..end]), short(replacement))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_line_changes_preserve_unicode_and_line_endings() {
        let base = "<b style={{color:'red'}}>Hello</b>\r\n";
        let mine = base.replace("red", "blue");
        let team = base.replace("Hello", "สวัสดี");
        assert_eq!(merge("page.jsx", base.as_bytes(), mine.as_bytes(), team.as_bytes()), Some(team.replace("red", "blue").into_bytes()));
        assert!(preview(base.as_bytes(), team.as_bytes()).contains("สวัสดี"));
    }

    #[test]
    fn competing_changes_to_one_dimension_require_review() {
        for (base, mine, team) in [
            ("width:10.5px", "width:20.5px", "width:10.8px"),
            ("-.5rem", "+.5rem", "-.8rem"),
            ("+10.5%", "-10.5%", "+10.5px"),
            ("1.e+2", "2.e+2", "1.e+3"),
            ("10.", "20.", "10.5"),
        ] {
            assert_eq!(combine(base, mine, team), None, "{base}");
            assert_eq!(combine(base, team, mine), None, "{base}");
        }
    }

    #[test]
    fn separate_dimensions_merge_on_one_line() {
        let base = "ระยะ: -.5rem 10.5%";
        let mine = base.replace("-.5rem", "+.8em");
        let team = base.replace("10.5%", "20.5px");
        assert_eq!(combine(base, &mine, &team).as_deref(), Some("ระยะ: +.8em 20.5px"));
    }

    #[test]
    fn unsafe_combinations_require_review() {
        assert!(merge("a.css", b"width:100px", b"width:200px", b"width:110px").is_none());
        assert!(merge("a.html", b"<p></p>", b"<p>a</p>", b"<p>b</p>").is_none());
        assert!(merge("a.html", b"abc", b"\0bc", b"abz").is_none());
        assert!(merge("a.json", b"{}", b"{", b"{}").is_none());
    }

    #[test]
    fn independent_board_copies_merge_and_competing_dimensions_conflict() {
        let path = ".figcraft-design-boards.json";
        let mine = br#"{"a.html":[100,200]}"#;
        let team = br#"{"b.html":[300,400]}"#;
        let merged = merge(path, b"", mine, team).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&merged).unwrap(), serde_json::json!({"a.html":[100,200],"b.html":[300,400]}));
        assert!(merge(path, b"{}", mine, br#"{"a.html":[300,400]}"#).is_none());
    }
}
