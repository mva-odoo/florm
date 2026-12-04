// Les syntaxes de la coloration : celles de syntect, plus le Markdown de Florm
// (assets/Markdown.sublime-syntax), reliées ici une fois pour toutes. Au démarrage, Florm charge ce
// jeu déjà relié, aussi vite que celui de syntect seul ; les relier à chaque lancement prenait du temps.
// Windows : incorpore aussi l'icône dans florm.exe (Explorateur, raccourcis, barre des tâches).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/Markdown.sublime-syntax");
    let md = std::fs::read_to_string("assets/Markdown.sublime-syntax").expect("assets/Markdown.sublime-syntax");
    let md = syntect::parsing::SyntaxDefinition::load_from_str(&md, true, None).expect("Markdown.sublime-syntax");
    let mut b = syntect::parsing::SyntaxSet::load_defaults_newlines().into_builder();
    // the last one added wins (syntect looks for a syntax from the end): it takes the place of syntect's Markdown
    b.add(md);
    let ss = b.build();
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("syntaxes.packdump");
    syntect::dumps::dump_to_file(&ss, &out).expect("syntaxes.packdump");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("packaging/windows/florm.ico");
        res.compile().expect("icône Windows");
    }
}
