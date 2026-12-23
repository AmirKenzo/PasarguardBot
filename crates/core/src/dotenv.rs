use std::collections::HashMap;
use std::path::Path;

/// The rules of python-decouple: no escapes, no inline comments, one line per value.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), unquote(value.trim()).to_string()))
        .collect()
}

pub fn read(path: &Path) -> std::io::Result<Vec<(String, String)>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(parse(&text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

pub fn merge(
    file_pairs: Vec<(String, String)>,
    process: impl IntoIterator<Item = (String, String)>,
) -> HashMap<String, String> {
    file_pairs.into_iter().chain(process).collect()
}

fn unquote(value: &str) -> &str {
    ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_decouple() {
        let text = "\u{feff}A=1\r\n# B=no\n  C = ' x ' \nD=\"a\\nb\"\nE=pass#word # note\nF=x=y=\nG=\nH='\nexport I=1\nnoise\nA=2\n";
        let expected = [
            ("A", "1"),
            ("C", " x "),
            ("D", "a\\nb"),
            ("E", "pass#word # note"),
            ("F", "x=y="),
            ("G", ""),
            ("H", "'"),
            ("export I", "1"),
            ("A", "2"),
        ];
        assert_eq!(parse(text), expected.map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(merge(parse(text), [])["A"], "2");
    }
}
