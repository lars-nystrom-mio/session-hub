//! What build.rs says about the modules' `slots.slint`.
#[path = "../drawn.rs"]
mod drawn;

use std::path::Path;

/// What `Over` and `OnRow` are said to have wrong, and which of them there are.
fn look_into(name: &str, slots: &str) -> (Vec<&'static str>, String) {
    let folder = std::env::temp_dir().join(format!("drawn-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let other = r#"
        import { Button } from "std-widgets.slint";
        component Deep { if true: Rectangle { for i in 3: TouchArea { } } }
        component Touched inherits TouchArea { }
        export { Button, Deep, Touched }
    "#;
    std::fs::write(folder.join("other.slint"), other).unwrap();
    let file = folder.join("slots.slint");
    std::fs::write(&file, slots).unwrap();
    let (has, wrong) = drawn::look_into(&file, ["Over", "OnRow"]);
    std::fs::remove_dir_all(folder).unwrap();
    (has, wrong.join("\n"))
}

#[test]
fn both_are_optional() {
    let has = |name, slots| {
        let (has, wrong) = look_into(name, slots);
        assert_eq!(wrong, "");
        has
    };
    let old = "export component Mark { TouchArea { } } export component Side { height: 0px; }";
    assert!(has("old", old).is_empty());
    assert_eq!(has("over", "export component Over { }"), ["Over"]);
    let rows = "component Snow { } export { Snow as OnRow }";
    assert_eq!(has("rows", rows), ["OnRow"]);
    // Building it says what is wrong.
    assert!(has("broken", "export component Over { ").is_empty());
}

#[test]
fn what_only_draws_is_let_through() {
    let slots = r#"
        component Flake inherits Rectangle { opacity: 0.5; drop-shadow-blur: 2px; clip: true; }
        export component Over {
            in property <int> n: 3;
            property <length> down;
            Timer { interval: 1s; triggered => { root.down += 1px; } }
            for i in root.n: Flake { y: root.down; animate y { duration: 1s; } }
            if root.n > 1: HorizontalLayout { VerticalLayout { Flake { } } GridLayout { Row { Flake { } } } }
            Path { MoveTo { x: 0; y: 0; } LineTo { x: 1; y: 1; } }
            Text { text: "*"; accessible-role: none; }
            Image { accessible-role: AccessibleRole.none; }
        }
    "#;
    assert_eq!(look_into("draws", slots), (vec!["Over"], String::new()));
}

#[test]
fn what_could_take_something_is_refused() {
    for (n, what) in [
        "TouchArea { }",
        "FocusScope { }",
        "TextInput { }",
        "Flickable { }",
        "SwipeGestureHandler { }",
        "StyledText { }",
        "PopupWindow { }",
        "ContextMenuArea { Menu { } }",
        "Button { }",
        "Deep { }",
        "Touched { }",
        "Rectangle { if true: TouchArea { } }",
        "for i in 3: TouchArea { }",
        // A screen reader would come to these.
        r#"Text { text: "a"; }"#,
        "Image { }",
        "Rectangle { accessible-role: button; }",
    ]
    .into_iter()
    .enumerate()
    {
        let import = r#"import { Button, Deep, Touched } from "other.slint";"#;
        let slots = format!("{import} export component OnRow {{ {what} }}");
        let (has, wrong) = look_into(&format!("refused-{n}"), &slots);
        assert_eq!(has, ["OnRow"], "{what}");
        assert!(wrong.starts_with("OnRow in slots.slint "), "{what}");
        println!("{wrong}");
    }
    let root = "export component Over inherits TouchArea { }";
    assert!(!look_into("root", root).1.is_empty());
}

#[test]
fn the_modules_here_are_fine() {
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("modules");
    for folder in ["none", "example"] {
        let slots = all.join(folder).join("slots.slint");
        let (has, wrong) = drawn::look_into(&slots, ["Over", "OnRow"]);
        assert_eq!((has, wrong), (vec!["Over", "OnRow"], vec![]), "{folder}");
    }
}
