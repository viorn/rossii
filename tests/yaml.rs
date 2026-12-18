//! Tests for the minimal YAML reader used by rossii sets and goose's
//! `config.yaml` (port of the `js-yaml` usage in `rossii-config.ts`).

use rossii::yaml::parse;
use serde_json::{Value, json};

#[test]
fn flat_mapping_with_scalars_and_comments() {
    let doc = parse(
        "# leading comment\n\
         name: main\n\
         title: 'Main set'\n\
         enabled: true\n\
         disabled: false\n\
         empty:\n\
         nothing: null\n\
         tilde: ~\n\
         count: 42\n\
         ratio: 2.5\n\
         inline: value # trailing comment\n",
    )
    .unwrap();
    assert_eq!(
        doc,
        json!({
            "name": "main",
            "title": "Main set",
            "enabled": true,
            "disabled": false,
            "empty": null,
            "nothing": null,
            "tilde": null,
            "count": 42,
            "ratio": 2.5,
            "inline": "value",
        })
    );
}

#[test]
fn nested_maps_and_lists() {
    let doc = parse(
        "builtins:\n\
         \x20 - developer\n\
         \x20 - analyze\n\
         extensions:\n\
         \x20 fetch:\n\
         \x20   enabled: true\n\
         \x20   type: stdio\n\
         \x20   args:\n\
         \x20     - mcp-server-fetch\n\
         \x20     - --verbose\n",
    )
    .unwrap();
    assert_eq!(
        doc,
        json!({
            "builtins": ["developer", "analyze"],
            "extensions": {
                "fetch": {
                    "enabled": true,
                    "type": "stdio",
                    "args": ["mcp-server-fetch", "--verbose"],
                }
            }
        })
    );
}

#[test]
fn flow_collections_and_empty_values() {
    let doc = parse(
        "empty_list: []\n\
         empty_map: {}\n\
         flow: [developer, analyze]\n\
         quoted: \"a: b # c\"\n",
    )
    .unwrap();
    assert_eq!(
        doc,
        json!({
            "empty_list": [],
            "empty_map": {},
            "flow": ["developer", "analyze"],
            "quoted": "a: b # c",
        })
    );
}

#[test]
fn literal_block_scalar_keeps_lines() {
    let doc = parse(
        "name: main\n\
         systemPrompt: |\n\
         \x20 Ты разработчик.\n\
         \x20 Вторая строка.\n\
         builtins:\n\
         \x20 - developer\n",
    )
    .unwrap();
    assert_eq!(
        doc,
        json!({
            "name": "main",
            "systemPrompt": "Ты разработчик.\nВторая строка.\n",
            "builtins": ["developer"],
        })
    );
}

#[test]
fn block_scalar_chomping_and_indentation() {
    let doc = parse(
        "stripped: |-\n\
         \x20 no trailing newline\n\
         kept: |+\n\
         \x20 text\n\
         \n\
         folded: >\n\
         \x20 one\n\
         \x20 two\n",
    )
    .unwrap();
    assert_eq!(doc["stripped"], json!("no trailing newline"));
    assert_eq!(doc["kept"], json!("text\n\n"));
    assert_eq!(doc["folded"], json!("one two\n"));
}

#[test]
fn list_items_that_are_maps() {
    let doc = parse(
        "items:\n\
         \x20 - name: first\n\
         \x20   value: 1\n\
         \x20 - name: second\n\
         \x20   value: 2\n",
    )
    .unwrap();
    assert_eq!(
        doc,
        json!({
            "items": [
                {"name": "first", "value": 1},
                {"name": "second", "value": 2},
            ]
        })
    );
}

#[test]
fn windows_and_urls_stay_strings() {
    let doc = parse(
        "cmd: C:\\tools\\server.exe\n\
         uri: https://mcp.example.com/sse\n",
    )
    .unwrap();
    assert_eq!(doc["cmd"], json!("C:\\tools\\server.exe"));
    assert_eq!(doc["uri"], json!("https://mcp.example.com/sse"));
}

#[test]
fn invalid_documents_are_rejected() {
    assert!(parse("").is_none());
    assert!(parse("# only comments\n").is_none());
    assert!(parse("key: [unclosed\n").is_none());
    // Indentation that does not belong to any parent.
    assert!(parse("top:\n      child: 1\n    stray: 2\n").is_none());
}

#[test]
fn parse_file_reads_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("set.yaml");
    std::fs::write(&path, "name: x\ntitle: X\n").unwrap();
    let doc: Value = rossii::yaml::parse_file(&path).unwrap();
    assert_eq!(doc["title"], json!("X"));
    assert!(rossii::yaml::parse_file(&dir.path().join("missing.yaml")).is_none());
}
