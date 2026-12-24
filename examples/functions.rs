//! Lists the functions and methods in source files of any supported language.
//! Usage: cargo run --example functions -- <file>...

use polyparse::{Kind, Source, SourceType};

fn main() {
    for path in std::env::args().skip(1) {
        let Some(ty) = SourceType::from_path(&path) else {
            eprintln!("{path}: unknown file type");
            continue;
        };
        let text = std::fs::read_to_string(&path).expect("cannot read file");
        let ret = Source::from_str(&text, ty).parse();
        for d in &ret.diagnostics {
            eprintln!("{}", d.render(&path, &text));
        }
        for node in ret.program.root().descendants() {
            // Languages differ in node and field names; see the README.
            let name = match node.kind() {
                Kind::FunctionDeclaration => node.child("id"),
                Kind::MethodDefinition => node.child("key"),
                Kind::MethodDeclaration | Kind::FuncDecl => node.child("name"),
                Kind::FunctionDef | Kind::AsyncFunctionDef | Kind::Def | Kind::ItemFn => None,
                _ => continue,
            };
            let name = name.map(|n| n.text()).or(node.str("name")).or(node.str("ident")).unwrap_or("(anonymous)");
            println!("{path}:{} {name}", node.span().start);
        }
    }
}
