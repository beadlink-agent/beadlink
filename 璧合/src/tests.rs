//! 测试模块：从 main.rs 末尾原样搬出（纯搬移，用例一行没改）。

    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("test-tmp");let p = base.join(format!("bihe-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// 落盘一次要多久，会不会随标签数变慢。
    /// 怀疑是「标签开多了文件栏就点不动」，而每点一行都会走一次保存（含 last_files）。
    /// 这里直接量保存本身：1 个文件 vs 10 个文件，各写 20 次取平均。
    /// 跑法：cargo test --release persist_cost -- --nocapture
    #[test]
    fn persist_cost_with_more_tabs() {
        let p = tmpdir("persist-cost");
        let mut one = secret::Config::with_defaults();
        one.last_files = vec!["C:/a/x.md".to_string()];
        let mut ten = one.clone();
        ten.last_files = (0..10).map(|i| format!("C:/a/file{i}.md")).collect();
        // 预热一次：首次写盘会带文件系统的一次性开销，不预热会把它算进第一个数
        let _ = secret::save_to(&p.join("warm.json"), &one);
        let t = std::time::Instant::now();
        for _ in 0..20 {
            let _ = secret::save_to(&p.join("one.json"), &one);
        }
        let ms_one = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let t = std::time::Instant::now();
        for _ in 0..20 {
            let _ = secret::save_to(&p.join("ten.json"), &ten);
        }
        let ms_ten = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        println!("PERSIST one_tab_ms={ms_one:.2} ten_tab_ms={ms_ten:.2}");
        // 不设阈值：这一条是「把数拿出来」，不是守卫。真变慢要人看数再决定怎么改。
    }

    /// 单击文件树的一行只能做一件事：文件 → 打开，目录 → 只展开/收起。
    /// 产品行为是 xiao ao 2026-12-10 定的（以前双击才开）。
    /// 谁要是哪天把这行改回 `double_clicked`，这条会立刻红。
    #[test]
    fn single_click_opens_file_but_only_toggles_dir() {
        assert_eq!(row_click_action(false), RowClick::OpenFile);
        assert_eq!(row_click_action(true), RowClick::ToggleDir);
        // 目录那一条顺带钉死：不许因为「顺手」把目录也当文件打开
        assert_ne!(row_click_action(true), RowClick::OpenFile);
    }

    /// 标签太长的处理：中间省略，头和尾都留着。
    /// 只砍尾巴会把一堆 `性能-*.md` 砍成同一个样子——它们前半相同、后半才是区分点。
    #[test]
    fn tab_label_keeps_both_ends_when_too_long() {
        // 够短的什么都不动
        assert_eq!(middle_ellipsis("main.rs", TAB_MAX_UNITS), "main.rs");
        assert_eq!(
            middle_ellipsis("性能-字节对照-20261206.md", TAB_MAX_UNITS),
            "性能-字节对照-20261206.md"
        );
        // 长的：省略号在中间，开头与「日期 + 扩展名」都得留住
        // （33 单位的「基本功第一批-完成情况-20261207.md」正好不超，所以这里用更长的那个）
        let long = "基本功第一批-完成情况汇总表-20261207.md";
        let cut = middle_ellipsis(long, TAB_MAX_UNITS);
        assert!(cut.contains('…'), "这么长应该省略：{cut}");
        assert!(cut.starts_with("基本功"), "开头要留住：{cut}");
        assert!(cut.ends_with("-20261207.md"), "尾巴要留住：{cut}");
        assert!(
            text_units(&cut) <= TAB_MAX_UNITS + 2,
            "省略后不该还超宽：{} 单位",
            text_units(&cut)
        );
        // 两个名字在「开头」不同：省略后仍然认得出不是同一个
        let a = middle_ellipsis("璧合-语义工具-非常长的一段说明-20261206.md", TAB_MAX_UNITS);
        let b = middle_ellipsis("璧合-界面规范-非常长的一段说明-20261206.md", TAB_MAX_UNITS);
        assert_ne!(a, b, "差异在开头，省略后仍要能区分：{a} / {b}");
        assert!(a.ends_with("-20261206.md") && b.ends_with("-20261206.md"));
    }

    /// 标签文字：平时只写文件名，只有真的重名才补上级目录。
    /// 全都挂前缀会把本来就能区分的文件名埋掉，所以「不重名」那一条也要钉住。
    #[test]
    fn tab_label_adds_parent_only_when_names_collide() {
        let a = PathBuf::from("C:/proj/docs/清单.md");
        let b = PathBuf::from("C:/proj/src/清单.md");
        let c = PathBuf::from("C:/proj/docs/别的.md");
        let all = vec![a.clone(), b.clone(), c.clone()];
        assert_eq!(tab_label(&c, &all), "别的.md", "不重名就只写文件名");
        assert_eq!(tab_label(&a, &all), "docs/清单.md");
        assert_eq!(tab_label(&b, &all), "src/清单.md");
        // 连上级目录名都一样，就再往上补一级，直到能分开
        let d1 = PathBuf::from("C:/p1/x/同名.md");
        let d2 = PathBuf::from("C:/p2/x/同名.md");
        let all2 = vec![d1.clone(), d2.clone()];
        assert_eq!(tab_label(&d1, &all2), "p1/x/同名.md");
        assert_eq!(tab_label(&d2, &all2), "p2/x/同名.md");
    }

    /// 顶栏收起必须按固定优先级：先 运行/AI，再 大纲/搜索，再主题，最后才动文件类；
    /// 保存与打开永远不在这张收起表里。
    /// 钉的是「按剩余宽度一格一格收」，不许退回原来那种「一刀切只剩三个图标」。
    #[test]
    fn top_bar_collapses_by_priority() {
        let run = 48.0;
        let ai = 44.0;
        // 宽窗：可收起的全留下
        let wide = fit_top_slots(2000.0, run, ai);
        for s in TopSlot::KEEP_ORDER {
            assert!(wide.contains(&s), "{s:?} 在宽窗下不该被收起");
        }
        // 预算为零：一张都留不下（保存/打开不在这张表里，另算）
        assert!(fit_top_slots(0.0, run, ai).is_empty());
        // 保存与打开被打上「永远在明面上」的标记，别的地方靠它判断
        assert!(TopSlot::Save.always_on_screen() && TopSlot::Open.always_on_screen());
        assert!(!TopSlot::Ai.always_on_screen());
        // 只够一格：留下的是表头那一格（搜索），不是最先被收的低频文件操作
        let one = fit_top_slots(TopSlot::Search.width(run, ai) + TOP_GAP + 1.0, run, ai);
        assert_eq!(one, vec![TopSlot::Search]);
        // 逐级加宽：只要 AI 回来了，比它更该留下的（运行/主题/大纲/搜索）必须都在
        for n in 0..=14 {
            let budget = (HIT + TOP_GAP) * n as f32 + 1.0;
            let keep = fit_top_slots(budget, run, ai);
            if keep.contains(&TopSlot::Ai) {
                for more_important in [
                    TopSlot::Run,
                    TopSlot::Theme,
                    TopSlot::Outline,
                    TopSlot::Search,
                ] {
                    assert!(
                        keep.contains(&more_important),
                        "AI 都留着了，{more_important:?} 不该缺席：{keep:?}"
                    );
                }
            }
            // 反过来一条：低频文件操作（重读/刷新/项目地图/删除）只有在
            // 搜索、大纲、主题、运行、AI、新建文件全都在时才有资格出现
            for low in [
                TopSlot::Reload,
                TopSlot::Refresh,
                TopSlot::Map,
                TopSlot::Delete,
            ] {
                if keep.contains(&low) {
                    for must in [
                        TopSlot::Search,
                        TopSlot::Outline,
                        TopSlot::Theme,
                        TopSlot::Run,
                        TopSlot::Ai,
                        TopSlot::NewFile,
                    ] {
                        assert!(
                            keep.contains(&must),
                            "{low:?} 这种低频操作留着了，{must:?} 却在菜单里：{keep:?}"
                        );
                    }
                }
            }
        }
    }

    /// 树里只许有一行「像选中」：填充色与描边都从这个行号算出来。
    /// 这条钉的是「来源唯一」——以前填充色读落盘那份 `cfg.tree_sel`，
    /// 切标签后行号走了、落盘那份没走，同一时刻两行各亮一半。
    #[test]
    fn selected_row_comes_from_the_live_row_only() {
        let p = tmpdir("sel-row");
        let a = p.join("a.md");
        let b = p.join("b.md");
        std::fs::write(&a, "a\n").unwrap();
        std::fs::write(&b, "b\n").unwrap();
        let files = vec![a.clone(), b.clone()];
        let dirs = vec![p.clone()];
        let rows = build_tree_rows(&p, &files, &dirs, &std::collections::HashSet::new());
        let i_b = rows
            .iter()
            .position(|r| matches!(r, TreeRow::File(x, _) if x == &b))
            .expect("b.md 应该有一行");
        // 行号指哪行就是哪行——落盘那份写的是 a，也必须让位给行号
        assert_eq!(
            selected_row_path(Some(i_b), &rows, a.to_str().unwrap()),
            Some(b.clone())
        );
        // 行号还没有时才退回落盘那份（启动第一帧）
        assert_eq!(
            selected_row_path(None, &rows, a.to_str().unwrap()),
            Some(a.clone())
        );
        // 行号越界也只退落盘那份，不会顺手亮别人的行
        assert_eq!(
            selected_row_path(Some(999), &rows, b.to_str().unwrap()),
            Some(b.clone())
        );
        // 两样都空：就是没有选中，不许随便给一行上底色
        assert_eq!(selected_row_path(None, &rows, ""), None);
    }

    /// 同一个文件被点很多次（连点八下、双击的第二下）只能存在一个标签。
    /// `open()` 靠 `tab_of` 挡住重复开；这里直接量这条规则本身。
    #[test]
    fn repeated_open_keeps_one_tab() {
        let p = tmpdir("tab-of");
        let f = p.join("a.md");
        std::fs::write(&f, "hello\n").unwrap();
        let mut tabs: Vec<Doc> = Vec::new();
        assert_eq!(tab_of(&tabs, &f), None, "还没开过，不该找到标签");
        tabs.push(Doc::load(f.clone()).unwrap());
        for _ in 0..8 {
            assert_eq!(tab_of(&tabs, &f), Some(0), "连点八下必须落回同一个标签");
        }
        // 另一个文件各归各的标签，互不串位
        let other = p.join("b.md");
        std::fs::write(&other, "x\n").unwrap();
        tabs.push(Doc::load(other.clone()).unwrap());
        assert_eq!(
            (tab_of(&tabs, &f), tab_of(&tabs, &other), tabs.len()),
            (Some(0), Some(1), 2)
        );
    }

    /// 快捷键必须看「按键事件自带的修饰键」，不能看帧级 `i.modifiers`。
    ///
    /// 真机实测（2026-12-07）：同一帧里事件的 modifiers 已经是 COMMAND，帧级的
    /// `i.modifiers` 还是 NONE，于是 `mods && key_pressed(P)` 永不成立——Ctrl+P
    /// 打不开面板就是这个原因。这条测试把那种输入原样喂进 egui：帧级留空，
    /// 只有事件自己带 COMMAND。
    #[test]
    fn shortcut_reads_event_modifiers_not_frame_state() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.modifiers = egui::Modifiers::NONE;
        raw.events.push(egui::Event::Key {
            key: egui::Key::P,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        ctx.begin_pass(raw);
        assert!(
            !ctx.input(|i| i.modifiers.command),
            "帧级修饰键是空的——这正是 bug 的现场，先钉住它"
        );
        assert!(
            hit(&ctx, egui::Modifiers::COMMAND, egui::Key::P),
            "事件自带 COMMAND，Ctrl+P 必须命中"
        );
        assert!(
            !hit(&ctx, egui::Modifiers::COMMAND, egui::Key::P),
            "同一个按键只能算一次，不能被两处动作各吃一遍"
        );
        let _ = ctx.end_pass();
    }

    /// Ctrl+Alt+1 不能被 Ctrl+1（AI 解释）吃掉：consume_key 忽略多余的 Alt，
    /// 所以带 Alt 的那条必须先判。改顺序就会同时触发两个动作。
    #[test]
    fn alt_shortcut_wins_over_plain() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::Num1,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        });
        ctx.begin_pass(raw);
        let alt_cmd = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
        assert!(hit(&ctx, alt_cmd, egui::Key::Num1), "布局预设该命中");
        assert!(
            !hit(&ctx, egui::Modifiers::COMMAND, egui::Key::Num1),
            "同一个按键不能再被 AI 解释吃一次"
        );
        let _ = ctx.end_pass();
    }

    /// 行操作三件在三行文件上各做一遍：内容与行序都要对得上。
    #[test]
    fn line_ops_on_three_lines() {
        let t = "aa\nbb\ncc\n";
        // 光标停在第 2 行中间（字符 4 就是 "bb" 的第二个 b）
        let (d, s) = line_op_duplicate(t, (4, 4));
        assert_eq!(d, "aa\nbb\nbb\ncc\n", "复制后应多一行 bb");
        assert_eq!(s, Some((6, 6)), "光标落在复制出来的那一行行首");

        let (k, s) = line_op_delete(t, (4, 4));
        assert_eq!(k, "aa\ncc\n", "删掉第 2 行");
        assert_eq!(s, Some((3, 3)));

        let (u, s, ok) = line_op_move(t, (4, 4), true);
        assert!(ok);
        assert_eq!(u, "bb\naa\ncc\n", "第 2 行挪到第 1 行");
        assert_eq!(s, Some((0, 3)), "挪完仍选中那一行");

        let (w, s, ok) = line_op_move(t, (4, 4), false);
        assert!(ok);
        assert_eq!(w, "aa\ncc\nbb\n", "第 2 行挪到最后");
        assert_eq!(s, Some((6, 9)));

        // 到头了就是没动，让调用方给一句说明
        assert!(!line_op_move(t, (0, 0), true).2, "第一行不能再上移");
        assert!(!line_op_move(t, (6, 6), false).2, "最后一行不能再下移");
    }

    /// 有选区就按整行处理：只选半行也要扩成整行，不许把一行切成半截
    /// （这是判据里点名的那条）。
    #[test]
    fn line_ops_expand_selection_to_whole_lines() {
        let t = "aa\nbb\ncc\n";
        let (k, _) = line_op_delete(t, (4, 7));
        assert_eq!(k, "aa\n", "选到行中间也要整行删");

        // 从第 1 行中间选到第 2 行中间：整块两行（aa/bb）复制一份
        let (d, _) = line_op_duplicate(t, (1, 4));
        assert_eq!(d, "aa\nbb\naa\nbb\ncc\n", "跨两行的选区复制两整行");
    }

    /// GBK 往返：中文编成 GBK 再解回来必须一字不差，而且这段字节不是合法 UTF-8
    /// （真机上「打开 GBK 文件不乱码」靠的就是这条兜底）。
    #[test]
    fn gbk_roundtrip_and_not_utf8() {
        let zh = "中文测试：璧合编辑器";
        let (bytes, _) = string_to_gbk(zh).expect("GBK 编码");
        assert!(
            std::str::from_utf8(&bytes).is_err(),
            "这段 GBK 不该被当成合法 UTF-8"
        );
        let (text, enc, _) = decode_bytes(&bytes, None);
        assert_eq!(text, zh);
        assert_eq!(enc, TextEnc::Gbk);
    }

    /// 换行：CRLF 文件读进来内部是 LF，写回去还是 CRLF；
    /// 切成 LF 之后写出去就真的没有 \r 了。
    #[test]
    fn eol_detect_and_write_back() {
        let crlf = "one\r\ntwo\r\n";
        let (text, _, eol) = decode_bytes(crlf.as_bytes(), None);
        assert_eq!(text, "one\ntwo\n", "编辑器内部统一 LF");
        assert_eq!(eol, Eol::Crlf);
        let out = encode_text(&text, TextEnc::Utf8, eol).unwrap();
        assert_eq!(out, crlf.as_bytes(), "原样写回 CRLF");
        let lf = encode_text(&text, TextEnc::Utf8, Eol::Lf).unwrap();
        assert!(!lf.contains(&b'\r'), "切成 LF 后不许留下 \\r");
        assert_eq!(lf, b"one\ntwo\n");
    }

    /// BOM：读进来要把 BOM 去掉（不然文件头多一个看不见的字符），写回去还要带上。
    #[test]
    fn utf8_bom_roundtrip() {
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        raw.extend_from_slice("hi\n".as_bytes());
        let (text, enc, _) = decode_bytes(&raw, None);
        assert_eq!(text, "hi\n");
        assert_eq!(enc, TextEnc::Utf8Bom);
        assert_eq!(encode_text(&text, enc, Eol::Lf).unwrap(), raw);
    }

    /// 行号必须与「按文本数换行」逐个对得上：折行时续行不许重复编号、
    /// 空行要占号、末行不能多算一行。这条测试是行号槽改动的护栏——
    /// 只看毫秒数看不出画错了。
    #[test]
    fn gutter_line_numbers_match_text() {
        let ctx = egui::Context::default();
        let text = "alpha\nbeta\n\ngamma 这一行很长很长很长很长很长很长很长很长很长很长很长很长\ndelta\nomega";
        for wrap in [false, true] {
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    let job = code_job(text, Some(Path::new("x.rs")), &Palette::dark(), 11.0, wrap, 80.0);
                    let g = ctx.fonts(|f| f.layout_job(job));
                    let everything = egui::Rect::from_min_size(
                        egui::pos2(0.0, 0.0),
                        egui::vec2(100_000.0, 100_000.0),
                    );
                    let rows = visible_gutter_rows(&g, 0.0, everything, 0.0, 21.0);
                    // 旧算法（从文本头部数）算出来的期望值
                    let mut idx = 0usize;
                    let mut expect: Vec<usize> = Vec::new();
                    for row in g.rows.iter() {
                        expect.push(line_of_char(text, idx));
                        idx += row.glyphs.len() + usize::from(row.ends_with_newline);
                    }
                    let got: Vec<usize> = rows.iter().map(|r| r.0).collect();
                    assert_eq!(got, expect, "wrap={wrap} 行号对不上");
                    assert!(got.windows(2).all(|w| w[0] <= w[1]), "行号必须单调不减");
                });
            });
        }
    }

    /// 分词器内部两处分配占多少：只有设了 BIHE_PERF_TOKENALLOC 才跑。
    ///
    /// 跑的是同一份基准、同一个「改字帧」。三行：每行 `Vec<char>`、每片段 `String`、
    /// 以及「帧内分配总量减去这两项」的差额（差额归 egui 与其它）。
    #[test]
    fn perf_token_alloc() {
        use std::sync::atomic::Ordering::Relaxed;
        let Ok(out) = std::env::var("BIHE_PERF_TOKENALLOC") else { return };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let big = match std::env::var("BIHE_PERF_FILE") {
            Ok(p) => PathBuf::from(p),
            Err(_) => root.join("tmp").join("perf-20k.rs"),
        };
        assert!(big.exists(), "基准文件不在：{}", big.display());
        let full = std::fs::read_to_string(&big).unwrap();
        let ctx = egui::Context::default();
        let cache: GalleyCache = Arc::new(std::sync::Mutex::new(None));
        let mut text = full;
        for _ in 0..3 {
            let _ = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
        }

        TOK_CHARS_N.store(0, Relaxed);
        TOK_CHARS_B.store(0, Relaxed);
        TOK_STR_N.store(0, Relaxed);
        TOK_STR_B.store(0, Relaxed);
        text.push('x');
        let (ms, big_allocs, frame_bytes, frame_calls) =
            frame_with_alloc_probe(&ctx, &mut text, cache.clone(), &big);
        let chars_n = TOK_CHARS_N.load(Relaxed);
        let chars_b = TOK_CHARS_B.load(Relaxed);
        let str_n = TOK_STR_N.load(Relaxed);
        let str_b = TOK_STR_B.load(Relaxed);

        let own = chars_b + str_b;
        let rest = frame_bytes.saturating_sub(own);
        let pct = |x: usize| x as f64 / frame_bytes.max(1) as f64 * 100.0;
        let count_share = (chars_n + str_n) as f64 / frame_calls.max(1) as f64 * 100.0;
        let report = format!(
            "基准: {}（{} 字节）\n改字帧整帧: {:.1} ms\n帧内分配: {} KB，共 {} 次；其中整段级 {} 次\n\n\
             | 来源 | 次数 | 字节 | 占字节 | 占次数 |\n|---|---|---|---|---|\n\
             | code_job 每行 Vec\u{3c}char\u{3e} | {} | {} KB | {:.1}% | {:.1}% |\n\
             | code_job 每片段 String | {} | {} KB | {:.1}% | {:.1}% |\n\
             | 两项合计 | {} | {} KB | {:.1}% | {:.1}% |\n\
             | 其余（egui galley、撤销、TextEdit 等） | {} | {} KB | {:.1}% | {:.1}% |\n",
            big.display(),
            std::fs::metadata(&big).map(|m| m.len()).unwrap_or(0),
            ms,
            frame_bytes / 1024,
            frame_calls,
            big_allocs,
            chars_n,
            chars_b / 1024,
            pct(chars_b),
            chars_n as f64 / frame_calls.max(1) as f64 * 100.0,
            str_n,
            str_b / 1024,
            pct(str_b),
            str_n as f64 / frame_calls.max(1) as f64 * 100.0,
            chars_n + str_n,
            own / 1024,
            pct(own),
            count_share,
            frame_calls.saturating_sub(chars_n + str_n),
            rest / 1024,
            pct(rest),
            100.0 - count_share,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    /// 降级高亮：关掉颜色以后，排版任务里的文字必须与原来逐字节一致。
    #[test]
    fn degrade_highlight_keeps_text_identical() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        for i in 0..12_000 {
            text.push_str(&format!("let x_{i} = \"s{i}\"; // 第 {i} 行\n"));
        }
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |_ui| {
                let colored = code_job(&text, Some(Path::new("x.rs")), &Palette::dark(), 11.0, false, f32::INFINITY);
                // 这一份 12000 行，已经超过阈值，走的是降级分支：只有一段
                assert_eq!(
                    colored.sections.len(),
                    1,
                    "超过阈值必须只保留一段（单色）"
                );
                assert_eq!(colored.text, text, "降级后文字必须一字不差");
                // 临时把阈值压低到 1 行，等于强制走降级分支
                let plain = {
                    let mut job = egui::text::LayoutJob::simple(
                        text.clone(),
                        egui::FontId::monospace(11.0),
                        egui::Color32::WHITE,
                        f32::INFINITY,
                    );
                    job.wrap.max_width = f32::INFINITY;
                    job
                };
                assert_eq!(colored.text, plain.text, "两条路的文字必须一致");
                // 没超阈值的那份仍然分段着色
                let small: String = text.lines().take(500).collect::<Vec<&str>>().join("\n");
                let small_job = code_job(&small, Some(Path::new("x.rs")), &Palette::dark(), 11.0, false, f32::INFINITY);
                assert!(small_job.sections.len() > 1, "小文件必须仍然分段着色");
                assert_eq!(small_job.text, small, "着色路径的文字也必须一字不差");
            });
        });
    }

    /// 打开大文件：骨架帧 vs 真正排版那一帧。
    #[test]
    fn open_big_file_first_frame() {
        let Ok(out) = std::env::var("BIHE_OPEN_REPORT") else { return };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let big = match std::env::var("BIHE_PERF_FILE") {
            Ok(p) => PathBuf::from(p),
            Err(_) => root.join("tmp").join("perf-20k.rs"),
        };
        assert!(big.exists(), "基准文件不在：{}", big.display());
        let mut text = std::fs::read_to_string(&big).unwrap();
        let ctx = egui::Context::default();
        let cache: GalleyCache = Arc::new(std::sync::Mutex::new(None));

        // 骨架帧：只画一句提示，不建编辑器
        let mut input = egui::RawInput::default();
        input.screen_rect =
            Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)));
        let t = std::time::Instant::now();
        let fo = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(egui::RichText::new("正在准备排版…").weak().small());
                });
            });
        });
        let ppp = fo.pixels_per_point;
        let _ = ctx.tessellate(fo.shapes, ppp);
        let skeleton = t.elapsed().as_secs_f64() * 1000.0;

        // 真正排版那一帧
        let (full, _) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);

        let report = format!(
            "基准: {}（{} 行）\n\n| 帧 | 毫秒 |\n|---|---|\n| 骨架帧（打开瞬间） | {:.2} |\n| 下一帧（整篇排版） | {:.1} |\n",
            big.display(),
            text.lines().count(),
            skeleton,
            full,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    /// 磁盘指纹：文件变长了就该看得出来；同一个文件连读两次要稳定。
    #[test]
    fn disk_fingerprint_changes() {
        let base = tmpdir("fp");
        let f = base.join("a.txt");
        std::fs::write(&f, "a\n").unwrap();
        let f1 = disk_fp(&f).expect("要有指纹");
        let f2 = disk_fp(&f).expect("再读一次");
        assert_eq!(f1, f2, "没改就该稳定");
        std::fs::write(&f, "a\nb\nc\n").unwrap();
        let f3 = disk_fp(&f).expect("改动后");
        assert_ne!(f1.1, f3.1, "长度变了必须看得出来");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 另存为的落点不许覆盖原文件：目标必须不存在，且写的内容跟编辑器一致。
    #[test]
    fn save_as_target_rules() {
        let base = tmpdir("saveas");
        let root = base.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let orig = root.join("a.rs");
        std::fs::write(&orig, "orig\n").unwrap();

        // 目标不存在 → 可以
        let t = new_dir_target(&root, &root, "notes/b.rs").unwrap();
        assert!(t.ends_with("b.rs"));
        // 目标已存在 → 拒绝（不许悄悄覆盖）
        assert!(new_dir_target(&root, &root, "a.rs").is_err());
        // 越界仍拒
        assert!(new_dir_target(&root, &root, "../x.rs").is_err());
        // 原文件必须一个字节没动
        assert_eq!(std::fs::read_to_string(&orig).unwrap(), "orig\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 草稿键要稳定：同一个路径永远同一个键，不同路径不许撞。
    #[test]
    fn draft_key_is_stable() {
        let a = std::path::Path::new(r"C:\x\a.rs");
        let b = std::path::Path::new(r"C:\x\b.rs");
        assert_eq!(draft_key(a), draft_key(a), "同一路径键要固定");
        assert_ne!(draft_key(a), draft_key(b), "不同路径不许撞键");
        assert_eq!(draft_key(a).len(), 16, "键是 16 位十六进制");
    }

    /// 全项目替换的快照能把一批文件整批写回：这是「没打开的文件也能撤销」的唯一办法。
    #[test]
    fn project_replace_snapshot_roundtrip() {
        let base = tmpdir("repsnap");
        let a = base.join("a.txt");
        let b = base.join("b.txt");
        std::fs::write(&a, "foo foo\n").unwrap();
        std::fs::write(&b, "foo\n").unwrap();
        let mut snap: Vec<(PathBuf, String)> = Vec::new();
        // 替换并留快照
        for f in [&a, &b] {
            let old = std::fs::read_to_string(f).unwrap();
            let (new_text, n) = replace_text(&old, "foo", "bar", true);
            assert!(n > 0);
            snap.push((f.to_path_buf(), old));
            std::fs::write(f, new_text).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "bar bar\n");
        // 整批写回
        for (path, old) in &snap {
            std::fs::write(path, old).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "foo foo\n", "a 要回到原样");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "foo\n", "b 要回到原样");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 全项目替换的账要先算对：几个文件、几处，跟实际改动一致才允许动手。
    /// 这里钉的是「统计口径」——用同一份命中列表算出文件数与处数。
    #[test]
    fn project_replace_counts() {
        let text_a = "foo bar foo\n";
        let text_b = "nothing here\n";
        let text_c = "foo\n";
        let (na, ha) = replace_text(text_a, "foo", "baz", true);
        let (nb, hb) = replace_text(text_b, "foo", "baz", true);
        let (nc, hc) = replace_text(text_c, "foo", "baz", true);
        assert_eq!((ha, hb, hc), (2, 0, 1), "每份文件各改几处");
        assert_eq!(na, "baz bar baz\n");
        assert_eq!(nb, text_b, "没命中的文件一个字不动");
        assert_eq!(nc, "baz\n");
        let files_changed = [ha, hb, hc].iter().filter(|n| **n > 0).count();
        let hits_total: usize = ha + hb + hc;
        assert_eq!((files_changed, hits_total), (2, 3), "2 个文件 3 处");
    }

    /// 缩进：每级宽度可配，Shift+Tab 退一级；回车要能算出上一行的缩进。
    #[test]
    fn indent_outdent_and_leading_ws() {
        assert_eq!(leading_ws("    let a = 1;"), "    ");
        assert_eq!(leading_ws("\tlet a = 1;"), "\t");
        assert_eq!(leading_ws("no indent"), "");

        let text = "    let a = 1;\n        let b = 2;\n";
        let all = (0, text.chars().count());
        let (out4, _) = outdent_block(text, all, 4);
        assert_eq!(out4, "let a = 1;\n    let b = 2;\n", "4 格档退一级");

        let (out2, _) = outdent_block(text, all, 2);
        assert_eq!(out2, "  let a = 1;\n      let b = 2;\n", "2 格档退一级");

        // tab 开头的行退一级就是去掉那个 tab
        let (outt, _) = outdent_block("\tx\n", (0, 3), 4);
        assert_eq!(outt, "x\n");
    }

    /// 注释切换：rs 用 //，py 用 #；整块注释再整块还原，内容要一字不差。
    #[test]
    fn comment_toggle_roundtrip() {
        let rs = std::path::Path::new("a.rs");
        let py = std::path::Path::new("a.py");
        assert_eq!(comment_marks(rs), ("//", ""));
        assert_eq!(comment_marks(py), ("#", ""));

        let text = "fn a() {}\n    let b = 1;\n}\n";
        let all = (0, text.chars().count());
        let (commented, on, range) = toggle_comments(text, all, comment_marks(rs));
        assert!(on, "应当是变成注释");
        assert!(commented.contains("// fn a() {}"), "第一行加上 //");
        // 缩进留在原处，注释符落在缩进之后（主流编辑器的做法）
        assert!(commented.contains("    // let b = 1;"), "缩进保留、注释符在其后");
        let (back, off, _) = toggle_comments(&commented, range, comment_marks(rs));
        assert!(!off, "再按一次应当还原");
        assert_eq!(back, text, "还原后必须与原文一字不差");

        let pytext = "x = 1\n";
        let (pc, _, _) = toggle_comments(pytext, (0, 6), comment_marks(py));
        assert!(pc.contains("# x = 1"), "py 用 #");
    }

    /// 替换：命中数要对得上，全换与换一处分开，没命中不动原文。
    #[test]
    fn replace_counts_and_replaces() {
        let text = "let a = 1;\nlet b = 1;\nlet c = 2;\n";
        let (out, n) = replace_text(text, "1", "9", true);
        assert_eq!(n, 2, "两处 1");
        assert_eq!(out.matches('9').count(), 2);
        let (out2, n2) = replace_text(text, "1", "9", false);
        assert_eq!(n2, 1, "只换一处");
        assert_eq!(out2.matches('9').count(), 1, "剩下的 1 不许动");
        let (out3, n3) = replace_text(text, "不存在", "x", true);
        assert_eq!(n3, 0);
        assert_eq!(out3, text, "没命中要一字不改");
        let (_, n4) = replace_text(text, "", "x", true);
        assert_eq!(n4, 0, "空查找词不换");
    }

    /// 跳行输入：1 到总行数收，越界和乱写都当场说清。
    #[test]
    fn goto_accepts_only_in_range() {
        assert_eq!(goto_target("8888", 12000).unwrap(), 8888);
        assert_eq!(goto_target(" 1 ", 12000).unwrap(), 1);
        assert!(goto_target("0", 12000).is_err(), "0 行不存在");
        assert!(goto_target("12001", 12000).is_err(), "超出总行数要拒");
        assert!(goto_target("abc", 12000).is_err(), "非数字要拒");
        assert!(goto_target("", 12000).is_err(), "空要拒");
    }

    /// 输入规则：允许相对路径（多级），四条越界一条都不许松。
    #[test]
    fn new_dir_name_rules() {
        assert!(validate_rel_path("").is_err(), "空名字应当拒绝");
        assert!(validate_rel_path("   ").is_err(), "全空格应当拒绝");
        assert_eq!(
            validate_rel_path("docs/notes").unwrap(),
            vec!["docs".to_string(), "notes".to_string()],
            "相对路径要拆成两段"
        );
        assert_eq!(
            validate_rel_path("src\\app\\main.rs").unwrap().len(),
            3,
            "反斜杠也要认"
        );
        assert!(validate_rel_path("/abs").is_err(), "以 / 开头的绝对路径要拒");
        assert!(validate_rel_path("C:\\x").is_err(), "带盘符要拒");
        assert!(validate_rel_path("../x").is_err(), "含 .. 要拒");
        assert!(validate_rel_path("a/../b").is_err(), "中间夹 .. 也要拒");
        assert!(validate_rel_path("a:b").is_err(), "带冒号要拒");
        assert_eq!(validate_rel_path(" 文档 ").unwrap(), vec!["文档".to_string()]);
    }

    /// 落点：同名不许建，父目录越界不许建，正常情况返回还不存在的路径。
    #[test]
    fn new_dir_target_guards() {
        let base = tmpdir("newdir");
        let root = base.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let multi = new_dir_target(&root, &root, "a/b").unwrap();
        assert!(multi.ends_with("b") && multi.parent().unwrap().ends_with("a"),
            "多级路径要拼出 a/b");
        let t = new_dir_target(&root, &root, "docs").unwrap();
        assert!(t.ends_with("docs"));
        assert!(!t.exists(), "还没建，不该存在");

        std::fs::create_dir_all(&t).unwrap();
        assert!(new_dir_target(&root, &root, "docs").is_err(), "同名应当拒绝");

        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(
            new_dir_target(&root, &outside, "x").is_err(),
            "父目录在项目外应当拒绝"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 项目根不许删，项目外也不许删。
    #[test]
    fn root_cannot_be_deleted() {
        let base = tmpdir("delroot");
        let root = base.join("proj");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        assert!(may_delete(&root, &root).is_err(), "项目根必须拒绝");
        assert!(may_delete(&root, &root.join("sub")).is_ok(), "子目录应当允许");
        let outside = base.join("out");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(may_delete(&root, &outside).is_err(), "项目外必须拒绝");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 非空目录的条目数要数对：空的是 0，两个文件是 2，再建个子目录是 3。
    #[test]
    fn dir_item_count_is_right() {
        let base = tmpdir("delcount");
        let d = base.join("d");
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(dir_item_count(&d), 0, "空目录应当是 0");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        std::fs::write(d.join("b.txt"), "b").unwrap();
        assert_eq!(dir_item_count(&d), 2, "两个文件应当是 2");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        assert_eq!(dir_item_count(&d), 3, "再加一个子目录应当是 3");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 行号槽装得下五位数，小文件也不会被撑开。
    #[test]
    fn gutter_fits_five_digits() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let font = egui::FontId::monospace(11.0);
                let need = ui.fonts(|f| {
                    f.layout_no_wrap("12000".to_string(), font.clone(), egui::Color32::WHITE)
                        .size()
                        .x
                });
                let big = gutter_width_for(ui, 12000, 11.0);
                assert!(
                    big >= need + 4.0,
                    "12000 行时行号槽 {big:.1} 装不下「12000」需要的 {need:.1}"
                );
                // 五位比四位宽，但不是无限宽
                assert!(big < 80.0, "行号槽被撑得太宽：{big:.1}");
                // 100 行的小文件仍是原来的 21，不许为了大文件把小的搞乱
                let small = gutter_width_for(ui, 100, 11.0);
                assert!((small - 21.0).abs() < 0.01, "百行文件的行号槽应当仍是 21：{small:.1}");
            });
        });
    }

    /// 打开别的目录里的文件时，文件树该切到哪：往上找 .git 或 Cargo.toml 的目录。
    #[test]
    fn project_root_follows_the_file() {
        let base = tmpdir("rootfor");
        let proj = base.join("proj");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        std::fs::write(proj.join("src").join("a.rs"), "fn main() {}\n").unwrap();
        assert_eq!(
            project_root_for(&proj.join("src").join("a.rs")).unwrap(),
            proj,
            "有 .git 就认那个目录"
        );

        // 往上一层一层找的行为也要验：把文件放在没有标记的子目录里，
        // 期望落在外面那个真项目根上（这里就是本仓库）。
        let deep = base.join("no-marker").join("deeper");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("y.txt"), "y\n").unwrap();
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            project_root_for(&deep.join("y.txt")).unwrap(),
            repo,
            "子目录没有标记时，往上找到带 Cargo.toml 的项目根"
        );
        // 注：「一路往上都没有标记」那一支没法在本机验——测试目录之外（例如 %TEMP%）
        // 建目录会被拒绝访问，而这个环境里所有可写位置都在仓库底下。
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 截断排查：一份文件从磁盘到画出来，每一层各有多少行。只有设了 BIHE_TRUNC_REPORT 才跑。
    ///
    /// 量四层：磁盘行数、Doc::load 读进内存的行数、交给编辑器排版的文本行数、
    /// 排版结果（galley）的行数。四层里哪一层先变少，断点就在那一层。
    #[test]
    fn truncation_layers() {
        let Ok(out) = std::env::var("BIHE_TRUNC_REPORT") else { return };
        let file = std::env::var("BIHE_TRUNC_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(r"C:\Users\xiaoa\DeepSeek Bot\tmp\bihe-bigtest\big-file.rs")
            });
        assert!(file.exists(), "文件不在：{}", file.display());

        let disk_bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        let disk_text = std::fs::read_to_string(&file).unwrap();
        let disk_lines = disk_text.lines().count();
        let disk_chars = disk_text.chars().count();

        // 第二层：应用真正用的那条路
        let doc = Doc::load(file.clone()).expect("Doc::load 返回 None");
        let mem_lines = doc.text.lines().count();
        let mem_chars = doc.text.chars().count();
        let tail_mem: String = doc.text.lines().last().unwrap_or("").to_string();

        // 第三、四层：交给编辑器排版，排出来多少行
        let ctx = egui::Context::default();
        let mut rows = 0usize;
        let mut galley_h = 0.0f32;
        let mut text_y = 0.0f32;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |_ui| {
                let job = code_job(&doc.text, Some(file.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                let g = ctx.fonts(|f| f.layout_job(job));
                rows = g.rows.len();
                galley_h = g.size().y;
                text_y = g.rect.height();
            });
        });

        let report = format!(
            "文件: {}\n\n| 层 | 行数 | 字符数 | 字节 |\n|---|---|---|---|\n\
             | 磁盘 | {} | {} | {} |\n\
             | Doc::load 读进内存 | {} | {} | {} |\n\
             | 排版结果 galley 行 | {} | - | - |\n\n\
             内存里最后一行：{}\n\
             galley 高 {:.1} px，内容矩形高 {:.1} px\n",
            file.display(),
            disk_lines,
            disk_chars,
            disk_bytes,
            mem_lines,
            mem_chars,
            doc.text.len(),
            rows,
            tail_mem,
            galley_h,
            text_y,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    /// 按键开销拆解：只有设了 BIHE_PERF_BREAKDOWN 才跑。
    ///
    /// 文件清单从 BIHE_PERF_FILES 读（分号分隔）。每一份都跑四类帧：
    /// 命中（文本没变）/ 清缓存不改字 / 改字（末尾加一个字）/ 三段单独量，
    /// 「其它」= 改字那一帧减去（分词 + 排版 + 行号槽）。
    ///
    /// 另记两格探针：那一帧里**与文本等长的分配**发生了几次（一次整段拷贝必然对应一次
    /// 这么大的分配），以及这一帧总共分配了多少字节。哈希不分配内存，所以它数不出来；
    /// 哈希那一头用「单次整文哈希多少毫秒」去反推——170 毫秒要上千次哈希才够，那不可能。
    #[test]
    fn perf_breakdown_keystroke() {
        let Ok(out) = std::env::var("BIHE_PERF_BREAKDOWN") else { return };
        let files: Vec<PathBuf> = match std::env::var("BIHE_PERF_FILES") {
            Ok(s) => s.split(';').filter(|x| !x.trim().is_empty()).map(PathBuf::from).collect(),
            Err(_) => vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tmp").join("perf-20k.rs")],
        };
        let ctx = egui::Context::default();
        let mut table = String::new();

        for big in files {
            assert!(big.exists(), "基准文件不在：{}", big.display());
            let full = std::fs::read_to_string(&big).unwrap();
            let bytes = full.len();
            let nlines = full.lines().count();
            let cache: GalleyCache = Arc::new(std::sync::Mutex::new(None));
            let mut text = full.clone();
            let mut hit: Vec<f64> = Vec::new();
            let mut cold: Vec<f64> = Vec::new();
            let mut miss: Vec<f64> = Vec::new();
            let mut big_allocs: Vec<usize> = Vec::new();
            let mut frame_bytes: Vec<usize> = Vec::new();
            let mut visible = 0usize;

            for _ in 0..2 {
                let _ = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
            }
            {
                let (_, v) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
                visible = v;
            }
            for _ in 0..4 {
                let (ms, _) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
                hit.push(ms);
            }
            for _ in 0..5 {
                text.push('x');
                let (ms, bigs, bytes_now, _calls) = frame_with_alloc_probe(&ctx, &mut text, cache.clone(), &big);
                miss.push(ms);
                big_allocs.push(bigs);
                frame_bytes.push(bytes_now);
            }
            for _ in 0..4 {
                if let Ok(mut g) = cache.lock() {
                    *g = None;
                }
                let (ms, _) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
                cold.push(ms);
            }

            let mut token: Vec<f64> = Vec::new();
            let mut layout: Vec<f64> = Vec::new();
            let mut gutter: Vec<f64> = Vec::new();
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    for _ in 0..3 {
                        let t = std::time::Instant::now();
                        let job =
                            code_job(&text, Some(big.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                        token.push(t.elapsed().as_secs_f64() * 1000.0);
                        let t = std::time::Instant::now();
                        let g = ctx.fonts(|f| f.layout_job(job));
                        layout.push(t.elapsed().as_secs_f64() * 1000.0);
                        let clip =
                            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
                        let t = std::time::Instant::now();
                        visible_gutter_rows(&g, 0.0, clip, 0.0, 21.0);
                        gutter.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                });
            });

            let m = pct(&miss, 0.5);
            let parts = pct(&token, 0.5) + pct(&layout, 0.5) + pct(&gutter, 0.5);
            let bigs = *big_allocs.iter().max().unwrap_or(&0);
            let fbytes = *frame_bytes.iter().max().unwrap_or(&0);
            table.push_str(&format!(
                "| {} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.2} | {:.1} | {} | {} |\n",
                big.file_name().and_then(|s| s.to_str()).unwrap_or("?"),
                bytes,
                nlines,
                pct(&hit, 0.5),
                pct(&cold, 0.5),
                m,
                pct(&token, 0.5),
                pct(&layout, 0.5),
                pct(&gutter, 0.5),
                m - parts,
                bigs,
                fbytes / 1024,
            ));
            let _ = visible;
        }

        let report = format!(
            "单位毫秒，p50。「整段分配」= 与文本等长的分配次数（一次整段拷贝必然有一条）；\
             「帧内分配」= 改字那一帧分配的总字节（KB）。\n\n\
             | 文件 | 字节 | 行数 | 命中 | 清缓存 | 改字 | 分词 | 排版 | 行号槽 | 其它 | 整段分配 | 帧内分配KB |\n\
             |---|---|---|---|---|---|---|---|---|---|---|---|\n{}",
            table
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    fn pct(v: &[f64], q: f64) -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let i = ((s.len() - 1) as f64 * q).round() as usize;
        s[i.min(s.len() - 1)]
    }

    /// 长文件性能自检：只有设了 BIHE_PERF_REPORT 才跑，平时不参与 cargo test。
    ///
    /// 为什么放在测试里而不是界面里：这台机器上没法给 egui 窗口投递真实点击与按键，
    /// 另起窗口还会抢走他正开着那个璧合的焦点。这里用无窗口的 egui 上下文跑**同一套**
    /// code_job / layout_job / visible_gutter_rows，量的是每帧真正在算的那几项。
    /// 它不是端到端界面延迟，报告里必须写明。
    ///
    /// 三种行数各量一遍（20000 / 5000 / 500），同一份基准文本切出来，别换文件。
    #[test]
    fn perf_long_file() {
        let Ok(out) = std::env::var("BIHE_PERF_REPORT") else { return };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let big = match std::env::var("BIHE_PERF_FILE") {
            Ok(p) => PathBuf::from(p),
            Err(_) => root.join("tmp").join("perf-20k.rs"),
        };
        assert!(big.exists(), "基准文件不在：{}", big.display());

        // 一、打开：与 App::open 同一条路——读盘拿全文，再算一次内容哈希
        let t = std::time::Instant::now();
        let full = std::fs::read_to_string(&big).unwrap();
        let read_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let _ = file_hash(&big);
        let hash_ms = t.elapsed().as_secs_f64() * 1000.0;
        let all_lines: Vec<&str> = full.lines().collect();

        let ctx = egui::Context::default();
        let mut table = String::new();
        let mut rows_seen = 0usize;

        for n in [20000usize, 5000usize, 500usize] {
            let text = all_lines
                .iter()
                .take(n)
                .copied()
                .collect::<Vec<&str>>()
                .join("\n");
            let mut layout_ms: Vec<f64> = Vec::new();
            let mut old_ms: Vec<f64> = Vec::new();
            let mut new_top: Vec<f64> = Vec::new();
            let mut new_mid: Vec<f64> = Vec::new();
            let mut type_ms: Vec<f64> = Vec::new();
            let mut visible = 0usize;

            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    // 排版：每次按键都要走这一遍（缓存键含整段文本，键一变就全量重排）
                    let mut galley = None;
                    for _ in 0..3 {
                        let t = std::time::Instant::now();
                        let job = code_job(&text, Some(big.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                        let g = ctx.fonts(|f| f.layout_job(job));
                        layout_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                        galley = Some(g);
                    }
                    let g = galley.unwrap();
                    rows_seen = g.rows.len();
                    let top_clip = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 700.0));
                    let mid_clip = egui::Rect::from_min_size(
                        egui::pos2(0.0, g.size().y * 0.5),
                        egui::vec2(800.0, 700.0),
                    );

                    // 改前的做法（参考实现，只留在测试里当对照）：每行从文本头部数一遍
                    let rounds = if n >= 20000 { 1 } else { 3 };
                    for _ in 0..rounds {
                        let t = std::time::Instant::now();
                        let mut idx = 0usize;
                        let mut acc = 0usize;
                        for row in g.rows.iter() {
                            idx += row.glyphs.len() + usize::from(row.ends_with_newline);
                            acc += line_of_char(&text, idx);
                        }
                        old_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                        std::hint::black_box(acc);
                    }

                    for _ in 0..rounds {
                        let t = std::time::Instant::now();
                        let r = visible_gutter_rows(&g, 0.0, top_clip, 0.0, 21.0);
                        new_top.push(t.elapsed().as_secs_f64() * 1000.0);
                        visible = r.len();
                    }
                    for _ in 0..rounds {
                        let t = std::time::Instant::now();
                        let r = visible_gutter_rows(&g, 0.0, mid_clip, 0.0, 21.0);
                        new_mid.push(t.elapsed().as_secs_f64() * 1000.0);
                        std::hint::black_box(r.len());
                    }
                });
            });

            // 打字：末尾连续打一百个字，每次量「改完到排版算完」
            let mut typed = text.clone();
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    for _ in 0..100 {
                        typed.push('x');
                        let t = std::time::Instant::now();
                        let job = code_job(&typed, Some(big.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                        let g = ctx.fonts(|f| f.layout_job(job));
                        std::hint::black_box(g);
                        type_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                });
            });

            table.push_str(&format!(
                "| {} 行 | {} | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms |\n",
                n,
                rows_seen,
                pct(&layout_ms, 0.5),
                pct(&old_ms, 0.5),
                pct(&new_top, 0.5),
                pct(&new_mid, 0.5),
                pct(&type_ms, 0.5),
            ));
            let _ = visible;
        }

        let report = format!(
            "基准文件: {}\n字节: {}\n\n打开（读盘 {:.2} + 内容哈希 {:.2}）= {:.2} ms\n\n\
             | 行数 | galley 行 | 全文排版 p50 | 行号槽 旧(参考) p50 | 行号槽 新(顶部) p50 | 行号槽 新(滚到中间) p50 | 按键 p50 |\n\
             |---|---|---|---|---|---|---|\n{}",
            big.display(),
            std::fs::metadata(&big).map(|m| m.len()).unwrap_or(0),
            read_ms,
            hash_ms,
            read_ms + hash_ms,
            table,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    #[test]
    fn code_before_docs_and_case_insensitive() {
        let dir = tmpdir("order");
        std::fs::write(dir.join("a.md"), "needle in doc\n").unwrap();
        std::fs::write(dir.join("b.rs"), "let Needle = 1;\n").unwrap();
        let files = vec![dir.join("a.md"), dir.join("b.rs")];
        let (hits, info) = search_project(&files, "needle");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, dir.join("b.rs"), "代码应排在文档前面");
        assert!(info.contains("2 处匹配"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_matching_bracket() {
        let text = "fn f(a: (i32)) { }";
        let chars: Vec<char> = text.chars().collect();
        let open = chars.iter().position(|c| *c == '(').unwrap();
        let close = find_matching_bracket(text, open).unwrap();
        assert_eq!(chars[close], ')');
        assert_eq!(find_matching_bracket(text, close).unwrap(), open, "反向也要配得回来");
        let brace = chars.iter().position(|c| *c == '{').unwrap();
        assert_eq!(chars[find_matching_bracket(text, brace).unwrap()], '}');
        assert!(find_matching_bracket("abc", 0).is_none(), "没有括号就返回空");
    }

    #[test]
    fn parses_check_output_into_lines() {
        let py = "Traceback (most recent call last):\n  File \"C:\\x\\a.py\", line 3\n    def foo(\n";
        assert_eq!(parse_diagnostics(py)[0].0, 3);

        let cargo = "error[E0308]: mismatched types\n --> src/main.rs:12:5\n  |\n";
        let d = parse_diagnostics(cargo);
        assert_eq!(d[0].0, 12);
        assert!(d[0].1.contains("mismatched"), "消息要跟着行号走");

        let node = "C:\\x\\a.js:7\n  bad token\n";
        assert_eq!(parse_diagnostics(node)[0].0, 7);

        assert!(parse_diagnostics("all good here").is_empty(), "没问题就返回空，不硬凑");
    }

    #[test]
    fn parse_multi_file_reply() {
        let reply = "这是说明\n### 文件: src/a.rs\n```rust\nfn a() {}\n```\n中间的话\n### 文件: src/b.rs\n```\nfn b() {}\n```\n";
        let ps = parse_proposals(reply);
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].path, "src/a.rs");
        assert_eq!(ps[0].code, "fn a() {}");
        assert_eq!(ps[1].path, "src/b.rs");
        assert_eq!(ps[1].code, "fn b() {}");
        assert!(parse_proposals("没有标记的回复").is_empty(), "格式不对就不猜");
    }

    #[test]
    fn refuses_paths_outside_workspace() {
        let dir = tmpdir("paths");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "x").unwrap();
        assert!(safe_rel_path(&dir, "src/a.rs").is_some());
        assert!(safe_rel_path(&dir, "../escape.rs").is_none());
        assert!(safe_rel_path(&dir, "C:/Windows/x.txt").is_none());
        assert!(safe_rel_path(&dir, "src/none.rs").is_none(), "不存在的文件不新建");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_marks_for_numbering() {
        assert_eq!(parse_line_range_any("3-5、30"), vec![3, 4, 5, 30]);
        assert_eq!(parse_line_range_any("7"), vec![7]);
        assert!(parse_line_range_any("").is_empty());
        assert!(parse_line_range_any("abc").is_empty());
    }

    #[test]
    fn prov_records_and_merges_ai_lines() {
        let dir = tmpdir("prov");
        assert!(record_ai_lines(&dir, "src/a.rs", 10, 12));
        assert!(record_ai_lines(&dir, "src/a.rs", 13, 15));
        assert_eq!(ai_lines_of(&dir, "src/a.rs"), "10-15", "相邻的段要合并");
        assert!(record_ai_lines(&dir, "src/a.rs", 30, 30));
        assert_eq!(ai_lines_of(&dir, "src/a.rs"), "10-15、30");
        assert_eq!(ai_lines_of(&dir, "src/b.rs"), "", "没记过的文件不该编出段落");
        let text = std::fs::read_to_string(prov_path(&dir)).unwrap();
        assert!(text.contains("\"by\": \"ai\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base_hash_detects_external_change() {
        let dir = tmpdir("base");
        let p = dir.join("a.txt");
        std::fs::write(&p, "one").unwrap();
        let h1 = file_hash(&p).unwrap();
        assert_eq!(file_hash(&p), Some(h1));
        std::fs::write(&p, "two").unwrap();
        assert_ne!(file_hash(&p), Some(h1), "被外部改过哈希就变了，落盘该被拦");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_range_and_replace() {
        assert_eq!(parse_line_range("10-25"), Some((10, 25)));
        assert_eq!(parse_line_range("7"), Some((7, 7)));
        assert_eq!(parse_line_range(" 3 - 4 "), Some((3, 4)));
        assert_eq!(parse_line_range("25-10"), None);
        assert_eq!(parse_line_range(""), None);
        assert_eq!(parse_line_range("a-b"), None);

        assert_eq!(replace_lines("a\nb\nc\nd", 2, 3, "X\nY"), "a\nX\nY\nd");
        assert_eq!(replace_lines("a\nb\nc\n", 2, 2, "Z"), "a\nZ\nc\n");
        assert_eq!(slice_by_lines("a\nb\nc\nd", 2, 3), "b\nc");
        assert_eq!(slice_by_lines("a\nb", 5, 9), "", "起点越界就返回空，不硬凑");
        assert_eq!(line_of_char("a\nbb\nc", 0), 1);
        assert_eq!(line_of_char("a\nbb\nc", 2), 2);
        assert_eq!(line_of_char("a\nbb\nc", 5), 3);
    }

    #[test]
    fn extract_code_block_from_reply() {
        let reply = "说明一句话\n```rust\nfn main() {}\n```\n后面还有话";
        assert_eq!(extract_code_block(reply).unwrap(), "fn main() {}");
        assert!(extract_code_block("没有围栏").is_none());
        let opened = "```\nabc\n";
        assert_eq!(extract_code_block(opened).unwrap(), "abc");
    }

    #[test]
    fn run_command_tiers() {
        assert_eq!(classify_cmd("cargo check").0, Risk::Safe);
        assert_eq!(classify_cmd("python -m pytest").0, Risk::Safe);
        assert_eq!(classify_cmd("explorer .").0, Risk::Confirm);
        assert_eq!(classify_cmd("echo hi > a.py").0, Risk::Confirm, "重定向会覆盖文件，要确认");
        assert_eq!(classify_cmd("del a.py").0, Risk::Forbidden);
        assert_eq!(
            classify_cmd("git status && rm -rf .").0,
            Risk::Forbidden,
            "复合命令按最严的一段算"
        );
        assert_eq!(classify_cmd("  ").0, Risk::Confirm, "空命令不放行也不报错");
    }

    #[test]
    fn map_finds_functions_and_skips_docs() {
        let dir = tmpdir("map");
        std::fs::write(dir.join("a.rs"), "fn one() {}\nstruct Two;\n").unwrap();
        std::fs::write(dir.join("b.py"), "def three():\n    pass\n").unwrap();
        std::fs::write(dir.join("c.md"), "# fn fake\n").unwrap();
        let files = vec![dir.join("a.rs"), dir.join("b.py"), dir.join("c.md")];
        let (map, info) = build_map(&files);
        let n: usize = map.iter().map(|f| outline::count(&f.syms)).sum();
        assert_eq!(n, 3, "只算代码文件里的定义，md 里的不算");
        assert!(info.contains("2 个代码文件"), "{info}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_no_match_honestly() {
        let dir = tmpdir("nomatch");
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
        let files = vec![dir.join("a.rs")];
        let (hits, info) = search_project(&files, "zzz");
        assert!(hits.is_empty());
        assert!(info.starts_with("没有匹配"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 大纲整行可点：有折叠箭头时命中区拆成左右两块，合起来是整行减去箭头那一小块；
    /// 没有箭头（或筛选时箭头不生效）就是整行一块。点名字、徽标、行号、缩进、右侧空白都算点行。
    #[test]
    fn outline_row_hit_covers_whole_row_except_fold_arrow() {
        let row = egui::Rect::from_min_max(egui::pos2(100.0, 40.0), egui::pos2(400.0, 62.0));
        let arrow = egui::Rect::from_min_max(egui::pos2(113.0, 40.0), egui::pos2(127.0, 62.0));
        let parts = sym_row_hit_rects(row, Some(arrow), true);
        assert_eq!(parts.len(), 2, "有箭头：箭头左一块、右一块");
        assert_eq!(parts[0].min, row.min);
        assert_eq!(parts[0].max.x, arrow.left());
        assert_eq!(parts[1].min.x, arrow.right());
        assert_eq!(parts[1].max, row.max);
        assert_eq!(
            parts[0].width() + parts[1].width(),
            row.width() - arrow.width(),
            "两块合起来是整行减去箭头"
        );
        // 只是边贴着边不算重叠：交集的宽或高必须为 0
        assert!(
            parts.iter().all(|p| {
                let inter = p.intersect(arrow);
                inter.width() <= 0.0 || inter.height() <= 0.0
            }),
            "箭头那一小块不算行命中区"
        );
        assert_eq!(sym_row_hit_rects(row, None, true), vec![row], "没有箭头：整行一块");
        assert_eq!(
            sym_row_hit_rects(row, Some(arrow), false),
            vec![row],
            "筛选时箭头不生效：整行都归点击"
        );
    }

    /// 跳行用的行首换算：1 起、按字符算、空行也占一行、越界夹到文末不 panic。
    #[test]
    fn line_start_char_matches_lines() {
        let t = "ab\ncd\n\nef";
        assert_eq!(line_start_char(t, 1), 0);
        assert_eq!(line_start_char(t, 2), 3);
        assert_eq!(line_start_char(t, 3), 6);
        assert_eq!(line_start_char(t, 4), 7);
        assert_eq!(line_start_char(t, 99), 9, "越界夹到文末");
    }

    /// 外部改动并排对比：左=编辑器里的版本，右=磁盘上的版本。
    /// 改了一行要落在同一行左右两侧；只在一边出现的行另一侧空着；
    /// 大段没改的中间行要收成 Gap，只留改动上下几行上下文。
    #[test]
    fn external_diff_aligns_editor_and_disk_versions() {
        let mine = "fn a() {}\nlet x = 1;\nlet y = 2;\n}\n";
        let disk = "fn a() {}\nlet x = 10;\nlet y = 2;\nlet z = 3;\n}\n";
        let rows = diff::diff_side_by_side(mine, disk);
        assert_eq!(rows[0].kind, diff::DiffKind::Same, "第一行两边一样");
        assert_eq!(rows[0].left.as_ref().unwrap().text, "fn a() {}");
        // 改的那一行：左边是编辑器里的旧内容，右边是磁盘上的新内容，同一行对齐
        assert_eq!(rows[1].kind, diff::DiffKind::Changed);
        assert_eq!(rows[1].left.as_ref().unwrap().text, "let x = 1;");
        assert_eq!(rows[1].right.as_ref().unwrap().text, "let x = 10;");
        assert_eq!(rows[1].left.as_ref().unwrap().no, 2);
        assert_eq!(rows[1].right.as_ref().unwrap().no, 2);
        // 磁盘新增的一行：只在右边（RightOnly），左边空
        let added = rows
            .iter()
            .find(|r| r.right.as_ref().map(|c| c.text.as_str()) == Some("let z = 3;"))
            .expect("应能找到磁盘新增的那一行");
        assert_eq!(added.kind, diff::DiffKind::RightOnly);
        assert!(added.left.is_none());
        assert_eq!(added.right.as_ref().unwrap().no, 4);

        // 编辑器里删掉一行：只在左边（LeftOnly）
        let shrunk = diff::diff_side_by_side("a\nGONE\nb\n", "a\nb\n");
        let gone = shrunk
            .iter()
            .find(|r| r.left.as_ref().map(|c| c.text.as_str()) == Some("GONE"))
            .expect("应能找到只在编辑器里的那一行");
        assert_eq!(gone.kind, diff::DiffKind::LeftOnly);
        assert!(gone.right.is_none());

        // 大段没改的中间行要收成 Gap，只留改动附近几行
        let many_same = format!("head\n{}tail\n", "same\n".repeat(40));
        let many_same2 = format!("head\n{}tail2\n", "same\n".repeat(40));
        let r2 = diff::diff_side_by_side(&many_same, &many_same2);
        let shown = diff::collapse_same(&r2, 3);
        assert!(
            shown
                .iter()
                .any(|r| matches!(r, diff::ShowRow::Gap(n) if *n >= 30)),
            "中间没改的行要收成一条 Gap"
        );
        assert!(shown.len() < 20, "只显示改动附近的上下文");
        assert!(
            shown.iter().any(|r| matches!(r, diff::ShowRow::Pair(p) if p.kind == diff::DiffKind::Changed)),
            "改动那行要留在展示行里"
        );

        // 两边完全一样：没有任何改动行
        let same = diff::diff_side_by_side("a\nb\n", "a\nb\n");
        assert!(same.iter().all(|r| r.kind == diff::DiffKind::Same));
    }

