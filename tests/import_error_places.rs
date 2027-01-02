//! An error in an imported file names that file, its line and its column.
use std::path::Path;
use std::process::Command;

const ENTRY: &str = "import fnc half from \"./m.atto\";\npub fnc main(): int { return half(4); }\n";

/// Build `entry`, as written on the command line, and return the error's place.
fn place(dir: &Path, entry: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(dir).args([entry, "-o", "out.wasm"]).output().unwrap();
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success(), "{entry} must not compile");
    text.split(": E_").next().unwrap().to_owned()
}

#[test]
fn errors_name_the_file_they_are_in() {
    let root = std::env::temp_dir().join(format!("atto-import-places-{}", std::process::id()));
    let dir = root.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write("a.atto", ENTRY);
    for (want, module) in [
        ("d/m.atto: 3:35", "// one\n\npub fnc half(int n): int { return oops; }\n"),
        ("d/m.atto: 3:35", "// one\n\npub fnc half(int n): int { return \"x\"; }\n"),
        ("d/m.atto: 3:39", "// one\n\npub fnc half(int n): int { return n / ; }\n"),
        ("d/m.atto: 3:21", "// one\n\npub fnc half(int n) int { return n; }\n"),
        ("d/m.atto: 3:66", "// one\n\npub fnc half(int n): int { let Array<int> xs = [1, 2]; return xs[true]; }\n"),
        ("d/m.atto: 4:46", "// one\n\npub fnc half(int n): int {\n  for (let i = 0; i < n; i++) do stdio.print(zip); done\n  return 1;\n}\n"),
        ("d/m.atto: 2:1", "// one\nimport fnc z from \"./nope.atto\";\npub fnc half(int n): int { return n; }\n"),
        ("d/a.atto: 1:1", "// one\n\nfnc half(int n): int { return n; }\n"),
    ] {
        write("m.atto", module);
        assert_eq!(place(&root, "d/a.atto"), want, "{module}");
    }

    // The file is written the way the entry file was.
    write("m.atto", "pub fnc half(int n): int { return oops; }\n");
    let absolute = dir.join("a.atto").display().to_string();
    for (from, entry, want) in [
        (&root, "./d/a.atto", "./d/m.atto: 1:35".to_owned()),
        (&dir, "a.atto", "m.atto: 1:35".to_owned()),
        (&dir, "../d/a.atto", "../d/m.atto: 1:35".to_owned()),
        (&dir, absolute.as_str(), format!("{}: 1:35", dir.join("m.atto").display())),
    ] {
        assert_eq!(place(from, entry), want, "{entry}");
    }

    // An error in the entry file still names the entry file.
    write("m.atto", "pub fnc half(int n): int { return n; }\n");
    write("a.atto", &ENTRY.replace("half(4)", "half(4) + oops"));
    assert_eq!(place(&root, "./d/a.atto"), "./d/a.atto: 2:40");
    std::fs::remove_dir_all(root).unwrap();
}
