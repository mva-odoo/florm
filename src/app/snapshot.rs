//! A picture of the window without a window: the frames drawn as in `ui`, their triangles filled on
//! the CPU, saved as a PNG. `FLORM_SNAPSHOT=out.png cargo test snapshot -- --nocapture`
//! (`FLORM_SNAPSHOT_SETTINGS`: a settings.toml to use, copied; the user's own is never written).

use super::*;
use egui::epaint::{ClippedPrimitive, Primitive};

struct Texture {
    size: [usize; 2],
    px: Vec<Color32>,
}

fn apply(textures: &mut HashMap<egui::TextureId, Texture>, delta: &egui::TexturesDelta) {
    for (id, d) in delta.set.iter().flat_map(|(id, ds)| ds.iter().map(move |d| (id, d))) {
        let egui::ImageData::Color(img) = &d.image;
        match d.pos {
            None => {
                textures.insert(*id, Texture { size: img.size, px: img.pixels.clone() });
            }
            Some([x0, y0]) => {
                let Some(t) = textures.get_mut(id) else { continue };
                for y in 0..img.size[1] {
                    for x in 0..img.size[0] {
                        t.px[(y0 + y) * t.size[0] + x0 + x] = img.pixels[y * img.size[0] + x];
                    }
                }
            }
        }
    }
}

fn sample(t: &Texture, u: f32, v: f32) -> [f32; 4] {
    // bilinear, as the GPU does for the font atlas
    let (w, h) = (t.size[0] as f32, t.size[1] as f32);
    let (x, y) = (u * w - 0.5, v * h - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |x: f32, y: f32| {
        let (x, y) = (x.clamp(0.0, w - 1.0) as usize, y.clamp(0.0, h - 1.0) as usize);
        let c = t.px[y * t.size[0] + x];
        [c.r() as f32, c.g() as f32, c.b() as f32, c.a() as f32]
    };
    let (a, b, c, d) = (at(x0, y0), at(x0 + 1.0, y0), at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}

/// The primitives filled into an RGBA picture of `w`×`h` pixels (premultiplied colors, gamma space).
fn rasterize(prims: &[ClippedPrimitive], textures: &HashMap<egui::TextureId, Texture>, ppp: f32, w: usize, h: usize) -> Vec<[f32; 4]> {
    let mut img = vec![[0.0f32; 4]; w * h];
    for p in prims {
        let Primitive::Mesh(mesh) = &p.primitive else { continue };
        let Some(tex) = textures.get(&mesh.texture_id) else { continue };
        let clip = p.clip_rect;
        let (cx0, cy0) = (((clip.min.x * ppp).floor().max(0.0)) as usize, ((clip.min.y * ppp).floor().max(0.0)) as usize);
        let (cx1, cy1) = (((clip.max.x * ppp).ceil() as usize).min(w), ((clip.max.y * ppp).ceil() as usize).min(h));
        for tri in mesh.indices.chunks_exact(3) {
            let v = [&mesh.vertices[tri[0] as usize], &mesh.vertices[tri[1] as usize], &mesh.vertices[tri[2] as usize]];
            let p: [egui::Pos2; 3] = std::array::from_fn(|i| (v[i].pos.to_vec2() * ppp).to_pos2());
            let area = (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[2].x - p[0].x) * (p[1].y - p[0].y);
            if area.abs() < 1e-6 {
                continue;
            }
            let minx = (p.iter().map(|q| q.x).fold(f32::MAX, f32::min).floor().max(0.0) as usize).max(cx0);
            let maxx = (p.iter().map(|q| q.x).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(cx1);
            let miny = (p.iter().map(|q| q.y).fold(f32::MAX, f32::min).floor().max(0.0) as usize).max(cy0);
            let maxy = (p.iter().map(|q| q.y).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(cy1);
            let col: [[f32; 4]; 3] = std::array::from_fn(|i| {
                let c = v[i].color;
                [c.r() as f32, c.g() as f32, c.b() as f32, c.a() as f32]
            });
            for y in miny..maxy {
                for x in minx..maxx {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((p[1].x - px) * (p[2].y - py) - (p[2].x - px) * (p[1].y - py)) / area;
                    let w1 = ((p[2].x - px) * (p[0].y - py) - (p[0].x - px) * (p[2].y - py)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
                    let vv = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
                    let t = sample(tex, u, vv);
                    let src: [f32; 4] = std::array::from_fn(|i| (w0 * col[0][i] + w1 * col[1][i] + w2 * col[2][i]) / 255.0 * t[i] / 255.0);
                    let d = &mut img[y * w + x];
                    for i in 0..4 {
                        d[i] = src[i] + d[i] * (1.0 - src[3]);
                    }
                }
            }
        }
    }
    img
}

#[test]
fn snapshot() {
    let Some(out) = std::env::var_os("FLORM_SNAPSHOT") else { return };
    let root = PathBuf::from(std::env::var("FLORM_SNAPSHOT_ROOT").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").into()));
    let dir = std::env::temp_dir().join(format!("florm_snapshot_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let settings = std::env::var_os("FLORM_SNAPSHOT_SETTINGS").and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    // the settings given, without the update check (each key once: a duplicate breaks the file)
    let settings: String = settings.lines().filter(|l| !l.starts_with("check_updates")).map(|l| format!("{l}\n")).collect();
    std::fs::write(dir.join("settings.toml"), format!("check_updates = false\n{settings}")).unwrap();
    let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("FLORM_CONFIG", &dir);
    let ppp: f32 = std::env::var("FLORM_SNAPSHOT_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(2.0);
    let (w, h) = (1500.0f32, std::env::var("FLORM_SNAPSHOT_HEIGHT").ok().and_then(|v| v.parse().ok()).unwrap_or(900.0f32));
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(ppp);
    super::claude_ui::NO_START.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut app = App::with_ctx(&ctx, Some(root.clone()));
    let mut textures = HashMap::new();
    let mut last = Vec::new();
    // a click where told (`FLORM_SNAPSHOT_CLICK=x,y`, `x,y,right`: a menu), at the end
    let click = std::cell::RefCell::new(Vec::new());
    let mut frame = |app: &mut App, n: usize| {
        for _ in 0..n {
            app.process_jobs();
            sidebar::set_font_size(app.settings.tree_font_size);
            let mut viewport = egui::ViewportInfo::default();
            viewport.native_pixels_per_point = Some(ppp);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
                viewports: std::iter::once((egui::ViewportId::ROOT, viewport)).collect(),
                events: click.borrow_mut().pop().into_iter().collect(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let c = ui.ctx().clone();
                app.handle_keys(&c);
                app.periodic(&c);
                app.title_row(ui);
                app.status_bar(ui);
                if app.files_shown() {
                    app.sidebar(ui);
                }
                if app.bottom.is_some() {
                    app.bottom_panel(ui);
                }
                app.central(ui);
                app.overlay_ui(&c);
                app.confirm_ui(&c);
            });
            apply(&mut textures, &out.textures_delta);
            out.textures_delta.clear();
            last = ctx.tessellate(out.shapes, out.pixels_per_point);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    frame(&mut app, 5);
    for f in std::env::var("FLORM_SNAPSHOT_FILES").unwrap_or_else(|_| "src/app/find.rs".into()).split(',') {
        app.open_path(root.join(f));
    }
    if std::env::var_os("FLORM_SNAPSHOT_TERMINAL").is_some() {
        app.bottom = Some(BottomTab::Terminal);
        frame(&mut app, 30);
        if let Some(id) = app.term.first_id() {
            app.term.paste(id, "clear; cat src/app/find.rs | head -12\r");
        }
    }
    // an update offered (its icon at the left of the preferences), a message of the moment
    if std::env::var_os("FLORM_SNAPSHOT_UPDATE").is_some() {
        app.upd.found = Some(crate::update::Update { version: "9.9.9".into(), page: String::new(), file: None, assets: Vec::new(), news: Vec::new() });
    }
    if let Ok(m) = std::env::var("FLORM_SNAPSHOT_STATUS") {
        app.set_status(m);
    }
    // commands to run before the picture (their ids of `[keys]`), e.g. "claude"
    for id in std::env::var("FLORM_SNAPSHOT_CMDS").unwrap_or_default().split(',').filter(|s| !s.is_empty()) {
        let cmd = crate::commands::by_id(id).unwrap_or_else(|| panic!("unknown command {id}"));
        app.exec(&ctx, cmd);
        frame(&mut app, 5);
    }
    // a conversation in the Claude tab: the text of a file printed by `cat` in its terminal
    // (`FLORM_SNAPSHOT_CLAUDE_TEXT`), the files it changed (`FLORM_SNAPSHOT_CLAUDE_CHANGED`, from the root)
    if let Ok(text) = std::env::var("FLORM_SNAPSHOT_CLAUDE_TEXT") {
        let argv: Vec<String> = ["sh", "-c", &format!("cat '{text}'; sleep 30")].iter().map(|s| s.to_string()).collect();
        let id = app.term.open_embedded(&ctx, &argv, root.clone(), &[]).unwrap();
        app.claude.term = Some(id);
        app.claude.dir = Some(root.clone());
    }
    // other conversations in the list (`FLORM_SNAPSHOT_CLAUDE_LIST=1`): one per state, and a history
    if std::env::var_os("FLORM_SNAPSHOT_CLAUDE_LIST").is_some() {
        let titles = [("Corriger le ctrl+enter du chat qui envoie deux fois le message quand on appuie vite", 1), ("Ajouter les labels aux PR", 2), ("Pourquoi le scroll est lent", 3), ("Revoir le README anglais", 0), ("Tests du débogueur", 0)];
        for (title, state) in titles {
            let mut c = app.claude_fresh(Some(super::claude_ui::LISTED));
            c.wish = Some(title.into());
            c.dir = Some(if state == 2 || state == 3 { root.join("odoo") } else { root.clone() });
            // its context and the tokens it used, as its status line gives them
            c.context = (40_000 + 45_000 * state as u64, 200_000);
            c.term_state.tokens = 120_000 + 900_000 * state as u64;
            c.idle_since = Some(Instant::now() - std::time::Duration::from_secs(60 * (5 + 40 * state as u64)));
            match state {
                1 => c.term_waiting = true,
                2 => {
                    c.busy = true;
                    c.busy_since = Some(Instant::now() - std::time::Duration::from_secs(95));
                }
                3 => c.mark_unseen(),
                _ => {}
            }
            app.claude_others.push(c);
        }
        for (k, title) in ["Release 1.130", "Icônes au trait", "Recherche dans le code", "Vue Git plus simple"].iter().enumerate() {
            app.claude_saved.push(super::claude_ui::SavedMeta::fake(k as u64 + 1, title, Some(root.clone())));
        }
        frame(&mut app, 5);
    }
    // what Claude said of its changes, for the review at its right (`FLORM_SNAPSHOT_CLAUDE_REVIEW=…/review.json`)
    if let Ok(json) = std::env::var("FLORM_SNAPSHOT_CLAUDE_REVIEW") {
        let file = std::env::temp_dir().join(format!("florm-snapshot-{}.json", std::process::id()));
        std::fs::copy(json, crate::claude_term::review_of(&file)).unwrap();
        app.claude.term_file = Some(file);
        app.claude.dir = Some(root.clone());
        frame(&mut app, 30);
    }
    // its journal shown (`FLORM_SNAPSHOT_CLAUDE_JOURNAL=…/session.jsonl`)
    if let Ok(t) = std::env::var("FLORM_SNAPSHOT_CLAUDE_JOURNAL") {
        app.claude.term_state.transcript = t;
        if let Some(r) = app.claude_review.as_mut() {
            r.tab = 1;
        }
        frame(&mut app, 30);
    }
    if let Ok(files) = std::env::var("FLORM_SNAPSHOT_CLAUDE_CHANGED") {
        app.claude.dir = Some(root.clone());
        app.claude.changed = files.split(',').map(|f| root.join(f)).collect();
        frame(&mut app, 30);
    }
    // a command handed over by Claude, as a card (`FLORM_SNAPSHOT_CARD="scripts/release.sh"`): the
    // script counted as changed by Claude, for its warning
    if let Ok(cmd) = std::env::var("FLORM_SNAPSHOT_CARD") {
        let first = cmd.split_whitespace().next().unwrap_or("");
        app.claude.changed.push(root.join(first));
        app.claude.cards.push(super::claude_ui::Card::new(cmd, root.display().to_string()));
        frame(&mut app, 5);
    }
    // the search column (`FLORM_SNAPSHOT_SEARCH=leave_tab`), its second result shown
    if let Ok(t) = std::env::var("FLORM_SNAPSHOT_SEARCH") {
        app.search.q.pattern = t;
        app.open_search();
        app.start_search();
        for _ in 0..50 {
            frame(&mut app, 2);
            std::thread::sleep(Duration::from_millis(20));
        }
        app.step_result(true);
        app.step_result(true);
        frame(&mut app, 5);
    }
    // pull requests (`FLORM_SNAPSHOT_PULLS=…/list.json`, from `gh pr list --json`)
    if let Ok(p) = std::env::var("FLORM_SNAPSHOT_PULLS") {
        frame(&mut app, 30);
        app.pr.fake(&std::fs::read_to_string(p).unwrap());
        frame(&mut app, 5);
    }
    // a commit of the Git view selected (`FLORM_SNAPSHOT_COMMIT=0`: the last one)
    if let Some(i) = std::env::var("FLORM_SNAPSHOT_COMMIT").ok().and_then(|v| v.parse().ok()) {
        frame(&mut app, 30);
        app.select_commit(i);
    }
    frame(&mut app, 60);
    if std::env::var_os("FLORM_SNAPSHOT_CONFIRM").is_some() {
        app.confirm = Some(Confirm::DiffOp { msg: "Annuler ce bloc dans « src/app/panes.rs » (vers la ligne 70) ?\n\nCe changement n'est pas encore dans un commit : il sera perdu.".into(), label: "undo".into(), op: DiffOp::Seq(Vec::new()), repo: None });
        frame(&mut app, 20);
    }
    if let Ok(at) = std::env::var("FLORM_SNAPSHOT_CLICK") {
        let v: Vec<&str> = at.split(',').collect();
        let pos = egui::pos2(v[0].parse().unwrap(), v[1].parse().unwrap());
        let button = if v.get(2) == Some(&"right") { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
        let press = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        // the last one first; then the pointer on the second row
        *click.borrow_mut() = vec![egui::Event::PointerMoved(pos + egui::vec2(40.0, 50.0)), press(false), press(true), egui::Event::PointerMoved(pos)];
        frame(&mut app, 25);
    }
    let (pw, ph) = ((w * ppp) as usize, (h * ppp) as usize);
    let img = rasterize(&last, &textures, ppp, pw, ph);
    let bytes: Vec<u8> = img.iter().flat_map(|c| [c[0], c[1], c[2]].map(|x| (x * 255.0).round().clamp(0.0, 255.0) as u8)).collect();
    image::save_buffer(&out, &bytes, pw as u32, ph as u32, image::ColorType::Rgb8).unwrap();
    eprintln!("snapshot: {}", PathBuf::from(&out).display());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Time of the frames after a change of tab (`FLORM_BENCH_TABS=1 cargo test --release bench_tabs -- --nocapture`).
#[test]
fn bench_tabs() {
    if std::env::var_os("FLORM_BENCH_TABS").is_none() {
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("florm_bench_tabs_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let settings = std::env::var_os("FLORM_SNAPSHOT_SETTINGS").and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let settings: String = settings.lines().filter(|l| !l.starts_with("check_updates")).map(|l| format!("{l}\n")).collect();
    std::fs::write(dir.join("settings.toml"), format!("check_updates = false\n{settings}")).unwrap();
    let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("FLORM_CONFIG", &dir);
    super::claude_ui::NO_START.store(true, std::sync::atomic::Ordering::Relaxed);
    let ctx = egui::Context::default();
    let mut app = App::with_ctx(&ctx, Some(root.clone()));
    let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
    let frame = |app: &mut App| {
        let t = Instant::now();
        app.process_jobs();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: screen, ..Default::default() }, |ui| {
            let c = ui.ctx().clone();
            app.handle_keys(&c);
            app.editor_input(&c);
            app.periodic(&c);
            app.title_row(ui);
            app.status_bar(ui);
            if app.files_shown() {
                app.sidebar(ui);
            }
            app.central(ui);
            let pending = std::mem::take(&mut app.pending);
            for p in pending {
                app.exec(&c, p);
            }
        });
        out.textures_delta.clear();
        let d = t.elapsed();
        let t2 = Instant::now();
        let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        (d, t2.elapsed())
    };
    for _ in 0..5 {
        frame(&mut app);
    }
    let files = ["src/app.rs", "src/terminal.rs", "src/editor_view.rs", "src/app/panels/status.rs", "assets/guide.md", "README.md", "Cargo.lock"];
    for f in files {
        app.open_path(root.join(f));
        for _ in 0..3 {
            frame(&mut app);
        }
    }
    app.open_claude();
    for _ in 0..3 {
        frame(&mut app);
    }
    let n = app.docs.len();
    for round in 0..3 {
        for i in 0..n {
            app.activate_tab(i);
            let mut line = format!("tour {round} onglet {i:<2} {:<28}", app.docs[i].title());
            for _ in 0..4 {
                let (d, t) = frame(&mut app);
                line.push_str(&format!(" {:>7.1}", (d + t).as_secs_f64() * 1000.0));
            }
            eprintln!("{line}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Idle, with a project and a file open, the window asks for no new frame: the disk is checked
/// by a thread of its own, which wakes it only when a file changed.
#[test]
fn idle_window_sleeps() {
    let dir = std::env::temp_dir().join(format!("florm_idle_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let proj = dir.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
    std::fs::write(proj.join("a.txt"), "one\n").unwrap();
    let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("FLORM_CONFIG", &dir);
    super::claude_ui::NO_START.store(true, std::sync::atomic::Ordering::Relaxed);
    let ctx = egui::Context::default();
    let mut app = App::with_ctx(&ctx, Some(proj.clone()));
    app.open_path(proj.join("a.txt"));
    let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
    let frame = |app: &mut App| {
        app.process_jobs();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: screen, focused: true, ..Default::default() }, |ui| {
            let c = ui.ctx().clone();
            app.handle_keys(&c);
            app.editor_input(&c);
            app.periodic(&c);
            app.title_row(ui);
            app.status_bar(ui);
            if app.files_shown() {
                app.sidebar(ui);
            }
            app.central(ui);
        });
        out.textures_delta.clear();
        out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX)
    };
    // the background work of the opening done (repositories, highlighting…)
    let mut delay = Duration::ZERO;
    for _ in 0..100 {
        delay = frame(&mut app);
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(delay > Duration::from_secs(60), "idle, a new frame is asked in {delay:?}: {:?}", ctx.repaint_causes());
    // a file changed by another program: the window is woken and reads it again
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(proj.join("a.txt"), "two\n").unwrap();
    let t = Instant::now();
    while app.docs[app.active].rope.to_string() != "two\n" {
        assert!(t.elapsed() < Duration::from_secs(10), "the change on disk was not seen");
        frame(&mut app);
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Claude tab as the user sees it (`FLORM_BENCH_REAL=1 cargo test --release bench_real -- --nocapture`):
/// their folder of projects, their settings and history of conversations, a long session, the
/// editor split with a file; the time of each part of a frame.
#[test]
fn bench_real() {
    if std::env::var_os("FLORM_BENCH_REAL").is_none() {
        return;
    }
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let root = home.join("src");
    let dir = std::env::temp_dir().join(format!("florm_bench_real_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data/claude")).unwrap();
    let settings = std::fs::read_to_string(home.join(".config/florm/settings.toml")).unwrap_or_default();
    let settings: String = settings.lines().filter(|l| !l.starts_with("check_updates")).map(|l| format!("{l}\n")).collect();
    std::fs::write(dir.join("settings.toml"), format!("check_updates = false\n{settings}")).unwrap();
    let _ = std::fs::copy(home.join(".local/share/florm/claude/list.json"), dir.join("data/claude/list.json"));
    let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("FLORM_CONFIG", &dir);
    super::claude_ui::NO_START.store(true, std::sync::atomic::Ordering::Relaxed);
    let ctx = egui::Context::default();
    let mut app = App::with_ctx(&ctx, Some(root.clone()));
    eprintln!("historique : {} conversations", app.claude_saved.len());
    let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1568.0, 856.0)));
    let mut parts: Vec<(&str, Duration)> = Vec::new();
    let frame = |app: &mut App, parts: &mut Vec<(&'static str, Duration)>| {
        parts.clear();
        let t = Instant::now();
        app.process_jobs();
        parts.push(("jobs", t.elapsed()));
        let out = ctx.run_ui(egui::RawInput { screen_rect: screen, ..Default::default() }, |ui| {
            let c = ui.ctx().clone();
            let t = Instant::now();
            app.periodic(&c);
            parts.push(("périodique", t.elapsed()));
            let t = Instant::now();
            app.title_row(ui);
            app.status_bar(ui);
            parts.push(("barres", t.elapsed()));
            let t = Instant::now();
            if app.files_shown() && app.show_sidebar {
                app.sidebar(ui);
            }
            parts.push(("barre latérale", t.elapsed()));
            let t = Instant::now();
            app.central(ui);
            parts.push(("centre", t.elapsed()));
            let t = Instant::now();
            app.claude_poll_all();
            parts.push(("claude_poll_all", t.elapsed()));
        });
        let t = Instant::now();
        let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        parts.push(("tessellation", t.elapsed()));
    };
    // the files of the screenshot, then the Claude tab beside them
    app.open_path(root.join("florm/src/app.rs"));
    app.exec(&ctx, crate::commands::by_id("claude").unwrap());
    let argv: Vec<String> = ["sh", "-c", "sleep 60"].iter().map(|s| s.to_string()).collect();
    app.claude.term = app.term.open_embedded(&ctx, &argv, root.join("florm"), &[]).ok();
    app.claude.dir = Some(root.join("florm"));
    app.claude.wish = Some("…".into());
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(8) {
        frame(&mut app, &mut parts);
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut sums: Vec<(&str, Duration, Duration)> = Vec::new();
    let n = 60;
    for _ in 0..n {
        frame(&mut app, &mut parts);
        for (k, d) in &parts {
            match sums.iter_mut().find(|s| s.0 == *k) {
                Some(s) => {
                    s.1 += *d;
                    s.2 = s.2.max(*d);
                }
                None => sums.push((k, *d, *d)),
            }
        }
    }
    for (k, d, w) in sums {
        eprintln!("{k:<16} moy. {:>7.2} ms  pire {:>7.2} ms", d.as_secs_f64() * 1000.0 / n as f64, w.as_secs_f64() * 1000.0);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
