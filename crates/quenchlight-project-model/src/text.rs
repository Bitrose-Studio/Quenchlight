//! Small readers for the text formats project systems use, where a full
//! parser would be a new dependency for a few fields: C# build rules, MSBuild
//! XML, solution files and Godot's `project.godot`.

/// `source` with `//` and `/* */` comments replaced by spaces. String
/// literals are kept intact, so a `//` inside quotes survives.
pub fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut previous = ' ';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// The double-quoted strings in `source`, unescaped for `\"` and `\\`.
pub fn quoted_strings(source: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut value = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        value.push(next);
                    }
                }
                '"' => break,
                _ => value.push(c),
            }
        }
        strings.push(value);
    }
    strings
}

/// The value of the first `<Tag>value</Tag>` element, trimmed. Enough for
/// MSBuild properties, which do not nest.
pub fn xml_element(source: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = source.find(&open)? + open.len();
    let end = source[start..].find(&close)? + start;
    Some(source[start..end].trim().to_owned())
}

/// The value of `attribute` on every `<tag ...>` element, in order.
pub fn xml_attribute_values(source: &str, tag: &str, attribute: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let mut values = Vec::new();
    let mut rest = source;
    while let Some(index) = rest.find(&open) {
        rest = &rest[index + open.len()..];
        // `<ProjectReference` must not match `<ProjectReferences`.
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') {
            continue;
        }
        let end = rest.find('>').unwrap_or(rest.len());
        if let Some(value) = attribute_in(&rest[..end], attribute) {
            values.push(value);
        }
    }
    values
}

fn attribute_in(tag: &str, attribute: &str) -> Option<String> {
    let mut rest = tag;
    loop {
        let index = rest.find(attribute)?;
        let before = rest[..index].chars().last();
        let after = rest[index + attribute.len()..].trim_start();
        rest = &rest[index + attribute.len()..];
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let Some(after) = after.strip_prefix('=') else {
            continue;
        };
        let after = after.trim_start();
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let value = &after[1..];
        let end = value.find(quote)?;
        return Some(value[..end].to_owned());
    }
}

/// A Godot-style config file: `[section]` headers and `key=value` lines.
#[derive(Debug, Default)]
pub struct ConfigFile {
    entries: Vec<(String, String, String)>,
}

impl ConfigFile {
    /// Parse `source`. Lines that are not `key=value` (comments, the rest of a
    /// value that spans lines) are skipped.
    pub fn parse(source: &str) -> Self {
        let mut entries = Vec::new();
        let mut section = String::new();
        for line in source.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_owned();
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim();
                if !key.is_empty() && !key.contains(['"', ' ', '(', ')']) {
                    entries.push((section.clone(), key.to_owned(), value.trim().to_owned()));
                }
            }
        }
        Self { entries }
    }

    /// The raw value of `key` in `section`.
    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(s, k, _)| s == section && k == key)
            .map(|(_, _, v)| v.as_str())
    }

    /// The value of `key` with surrounding quotes removed.
    pub fn string(&self, section: &str, key: &str) -> Option<String> {
        let value = self.get(section, key)?;
        Some(
            quoted_strings(value)
                .into_iter()
                .next()
                .unwrap_or_else(|| value.to_owned()),
        )
    }

    /// The keys and raw values of a section, in file order.
    pub fn section<'a>(&'a self, section: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.entries
            .iter()
            .filter(move |(s, _, _)| s == section)
            .map(|(_, k, v)| (k.as_str(), v.as_str()))
    }

    /// The section names, in file order, without repeats.
    pub fn sections(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for (section, _, _) in &self.entries {
            if names.last() != Some(&section.as_str()) && !names.contains(&section.as_str()) {
                names.push(section);
            }
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_are_removed_but_strings_kept() {
        let source = "a(\"x//y\"); // gone\n/* \"gone\" */ b(\"z\");";
        let stripped = strip_comments(source);
        assert_eq!(quoted_strings(&stripped), ["x//y", "z"]);
    }

    #[test]
    fn xml_values() {
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><OutputType> Exe </OutputType></PropertyGroup>
  <ItemGroup>
    <ProjectReference Include="..\Lib\Lib.csproj" />
    <ProjectReference Condition="'$(X)'=='1'" Include='..\Other\Other.csproj'/>
  </ItemGroup>
</Project>"#;
        assert_eq!(xml_element(source, "OutputType").as_deref(), Some("Exe"));
        assert_eq!(xml_element(source, "TargetFramework"), None);
        assert_eq!(
            xml_attribute_values(source, "ProjectReference", "Include"),
            [r"..\Lib\Lib.csproj", r"..\Other\Other.csproj"]
        );
        assert_eq!(
            xml_attribute_values(source, "Project", "Sdk"),
            ["Microsoft.NET.Sdk"]
        );
    }

    #[test]
    fn config_file() {
        let config = ConfigFile::parse(
            "; comment\nconfig_version=5\n\n[application]\nconfig/name=\"Game\"\nconfig/features=PackedStringArray(\"4.7\", \"Forward Plus\")\n[autoload]\nSettings=\"*res://settings.gd\"\n",
        );
        assert_eq!(config.get("", "config_version"), Some("5"));
        assert_eq!(
            config.string("application", "config/name").as_deref(),
            Some("Game")
        );
        assert_eq!(
            quoted_strings(config.get("application", "config/features").unwrap_or("")),
            ["4.7", "Forward Plus"]
        );
        assert_eq!(
            config.section("autoload").collect::<Vec<_>>(),
            [("Settings", "\"*res://settings.gd\"")]
        );
        assert_eq!(config.sections(), ["", "application", "autoload"]);
    }
}
