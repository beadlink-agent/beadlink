//! 符号解析：当前文件大纲与项目地图共用这一份。
//!
//! 不做完整语法分析，只认「结构」：类型（类/结构/枚举/接口/实现块）→ 方法 → 字段，
//! 以及顶层函数与常量。认得出层级的语言给树；认不出的语言退化为平铺（`SymSource::Flat`），
//! 不硬撑——「退化为平铺」这句话会写在面板的空状态里告诉人。
//!
//! 口径对齐 VS Code Outline 的三件事：
//! 1. 符号树跟的是**当前活动编辑器**；点一项把光标送到那一行。
//! 2. 光标移动时高亮「光标所在的那个符号」（取包含光标行、最深的那个）。
//! 3. 顶部有筛选框，输入即过滤——给 `sym_visible` 用（父节点因孩子命中而保留）。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymKind {
    Function,
    Method,
    Type,
    Field,
    Constant,
    Variable,
    Module,
    Impl,
}

impl SymKind {
    /// 面板里的类型徽标（1–2 个字符，固定列宽）。
    /// 为什么不用图标字体：egui 没有 VS Code 那套 codicon，自己画形状又认不出含义；
    /// 单字母徽标 + 悬停写中文类型名，比一堆认不出的几何图形诚实。
    pub fn badge(self) -> &'static str {
        match self {
            SymKind::Function => "ƒ",
            SymKind::Method => "m",
            SymKind::Type => "T",
            SymKind::Field => "p",
            SymKind::Constant => "c",
            SymKind::Variable => "v",
            SymKind::Module => "M",
            SymKind::Impl => "I",
        }
    }

    /// 悬停提示里的中文类型名（规范要求专业词说中文）。
    pub fn label(self) -> &'static str {
        match self {
            SymKind::Function => "函数",
            SymKind::Method => "方法",
            SymKind::Type => "类型（类 / 结构 / 枚举 / 接口）",
            SymKind::Field => "字段",
            SymKind::Constant => "常量",
            SymKind::Variable => "变量",
            SymKind::Module => "模块",
            SymKind::Impl => "实现块",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sym {
    pub name: String,
    /// 1 起：这一项定义在哪一行。
    pub line: usize,
    /// 1 起：这一项的范围到哪一行为止（光标跟随判断「在不在里面」用）。
    pub end_line: usize,
    pub kind: SymKind,
    pub children: Vec<Sym>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymSource {
    /// 认出了层级（Rust / Python / JS / TS）。
    Tree,
    /// 认不出层级，只按老办法平铺（其它语言）。
    Flat,
}

/// 解析一个文件的符号树。返回值第二项说明是「树」还是「平铺」。
pub fn parse_symbols(path: &std::path::Path, text: &str) -> (Vec<Sym>, SymSource) {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "rs" => (parse_rust(text), SymSource::Tree),
        "py" => (parse_python(text), SymSource::Tree),
        "js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs" => (parse_js(text), SymSource::Tree),
        _ => (parse_flat(text), SymSource::Flat),
    }
}

/// 一共多少个符号（含子孙）。项目地图的计数与人话提示用。
pub fn count(syms: &[Sym]) -> usize {
    syms.iter().map(|s| 1 + count(&s.children)).sum()
}

/// 找「光标所在的那个符号」的路径键（如 `Some("0.2")`）：包含该行的最深一个。
/// 面板用它高亮——只认一个，不许同时亮两个。
pub fn cursor_key(syms: &[Sym], cursor_line: usize, prefix: &str) -> Option<String> {
    let mut best: Option<String> = None;
    for (i, s) in syms.iter().enumerate() {
        if s.line <= cursor_line && cursor_line <= s.end_line {
            let key = format!("{prefix}{i}");
            best = Some(key.clone());
            if let Some(deeper) = cursor_key(&s.children, cursor_line, &format!("{key}.")) {
                best = Some(deeper);
            }
        }
    }
    best
}

/// 筛选匹配：名字含关键词（不分大小写）就算命中；或者有孩子命中。
/// 父节点因为孩子命中而保留——不然筛到的方法会没有归属。
pub fn sym_visible(s: &Sym, needle_lower: &str) -> bool {
    if s.name.to_lowercase().contains(needle_lower) {
        return true;
    }
    s.children.iter().any(|c| sym_visible(c, needle_lower))
}

// ---------------------------------------------------------------------------
// 去注释/去字符串：只留代码骨架，数花括号才不会被字符串里的 `{` 骗
// ---------------------------------------------------------------------------

struct Strip {
    in_block: bool,
    quote: Option<char>,
}

fn strip_rust(line: &str, st: &mut Strip) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if st.in_block {
            if c == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                st.in_block = false;
                i += 2;
            } else {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if let Some(q) = st.quote {
            if c == '\\' {
                i += 2;
                out.push_str("  ");
                continue;
            }
            if c == q {
                st.quote = None;
            }
            out.push(' ');
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            break;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            st.in_block = true;
            i += 2;
            out.push(' ');
            continue;
        }
        if c == '"' {
            st.quote = Some('"');
            out.push(' ');
            i += 1;
            continue;
        }
        // 字符字面量 `'x'` / `'\n'` 才吃掉；`'a` 这种是生命周期标记，不是字符串，不能吃
        if c == '\'' {
            let close = if i + 2 < chars.len() && chars[i + 2] == '\'' {
                Some(i + 2)
            } else if i + 3 < chars.len() && chars[i + 1] == '\\' && chars[i + 3] == '\'' {
                Some(i + 3)
            } else {
                None
            };
            if let Some(end) = close {
                i = end + 1;
                out.push_str("    ");
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn strip_c_like(line: &str, st: &mut Strip) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if st.in_block {
            if c == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                st.in_block = false;
                i += 2;
            } else {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if let Some(q) = st.quote {
            if c == '\\' {
                i += 2;
                out.push_str("  ");
                continue;
            }
            if c == q {
                st.quote = None;
            }
            out.push(' ');
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            break;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            st.in_block = true;
            i += 2;
            out.push(' ');
            continue;
        }
        if c == '"' || c == '\'' || c == '`' {
            st.quote = Some(c);
            out.push(' ');
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Python：去掉 `#` 注释与引号里的内容（三引号跨行要记住）。
fn strip_py(line: &str, st: &mut Strip) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = st.quote {
            if c == '\\' {
                i += 2;
                out.push_str("  ");
                continue;
            }
            if q == '#' {
                // 三引号：找连续三个
                if c == '"' && i + 2 < chars.len() && chars[i + 1] == '"' && chars[i + 2] == '"' {
                    st.quote = None;
                    i += 3;
                    out.push_str("   ");
                    continue;
                }
                if c == '\'' && i + 2 < chars.len() && chars[i + 1] == '\'' && chars[i + 2] == '\'' {
                    st.quote = None;
                    i += 3;
                    out.push_str("   ");
                    continue;
                }
                i += 1;
                out.push(' ');
                continue;
            }
            if c == q {
                st.quote = None;
            }
            out.push(' ');
            i += 1;
            continue;
        }
        if c == '#' {
            break;
        }
        if c == '"' || c == '\'' {
            // 三引号？
            let triple = i + 2 < chars.len() && chars[i + 1] == c && chars[i + 2] == c;
            if triple {
                st.quote = Some('#');
                i += 3;
                out.push_str("   ");
            } else {
                st.quote = Some(c);
                i += 1;
                out.push(' ');
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn brace_delta(s: &str) -> i32 {
    let mut d = 0;
    for c in s.chars() {
        match c {
            '{' => d += 1,
            '}' => d -= 1,
            _ => {}
        }
    }
    d
}

/// 一行里的 `{` 把作用域撑开之后，哪一行收回去（0 起行号）。
/// 找不到开括号（比如只有声明、或括号在很远的地方）就返回 None。
fn body_end(depth_before: &[i32], depth_after: &[i32], line_idx: usize) -> Option<usize> {
    let d0 = depth_before[line_idx];
    let mut opened = None;
    for j in line_idx..(line_idx + 12).min(depth_before.len()) {
        if depth_after[j] > d0 {
            opened = Some(j);
            break;
        }
        if depth_after[j] < d0 {
            return None;
        }
    }
    let opened = opened?;
    let mut k = opened;
    while k < depth_after.len() {
        if depth_after[k] <= d0 {
            return Some(k);
        }
        k += 1;
    }
    Some(depth_after.len().saturating_sub(1))
}

struct Raw {
    name: String,
    line: usize, // 0 起
    depth: i32,
    kind: SymKind,
    /// 有 `{...}` 体的容器 / 函数，才有范围；常量之类的叶子没有孩子
    container: bool,
}

/// 把「带缩进层级」的原始项按深度+范围拼成一棵树。
fn build_tree(raws: Vec<Raw>, end_lines: &[usize]) -> Vec<Sym> {
    // 先按顺序建节点，再挂父亲
    struct Node {
        sym: Sym,
        depth: i32,
    }
    let mut stack: Vec<Node> = Vec::new();
    let mut roots: Vec<Sym> = Vec::new();
    // 用「先建平表再按范围挂」的办法：这里栈里只放还没闭合的祖先
    let mut flat: Vec<(usize, i32, Sym)> = Vec::new(); // (行, 深度, sym)
    for (i, r) in raws.into_iter().enumerate() {
        // end_lines 里存的是 0 起行号，这里统一换成 1 起（Sym.line / Sym.end_line 都是 1 起）
        let end_line = (end_lines.get(i).copied().unwrap_or(r.line) + 1).max(r.line + 1);
        flat.push((
            r.line,
            r.depth,
            Sym {
                name: r.name,
                line: r.line + 1,
                end_line,
                kind: r.kind,
                children: Vec::new(),
            },
        ));
    }
    // 从后往前挂：每个节点找前面最近的、深度更小且范围包住它的节点当父亲
    let mut nodes = flat;
    let n = nodes.len();
    let mut parent: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        let (line_i, depth_i, _) = (&nodes[i].0, &nodes[i].1, &nodes[i].2);
        let _ = line_i;
        let mut p = None;
        for j in (0..i).rev() {
            if nodes[j].1 < *depth_i && nodes[j].2.end_line >= nodes[i].2.line {
                p = Some(j);
                break;
            }
        }
        parent[i] = p;
    }
    // 从后往前把孩子搬进父亲
    let mut children_of: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        if let Some(p) = parent[i] {
            children_of[p].push(i);
        }
    }
    fn build(i: usize, nodes: &mut Vec<(usize, i32, Sym)>, children_of: &[Vec<usize>]) -> Sym {
        let kids: Vec<Sym> = children_of[i].iter().map(|&c| build(c, nodes, children_of)).collect();
        let mut s = std::mem::replace(
            &mut nodes[i].2,
            Sym {
                name: String::new(),
                line: 0,
                end_line: 0,
                kind: SymKind::Variable,
                children: Vec::new(),
            },
        );
        s.children = kids;
        s
    }
    let mut result: Vec<Sym> = Vec::new();
    for i in 0..n {
        if parent[i].is_none() {
            result.push(build(i, &mut nodes, &children_of));
        }
    }
    let _ = (&mut stack, &mut roots);
    result
}

// ---------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------

fn parse_rust(text: &str) -> Vec<Sym> {
    let lines: Vec<&str> = text.lines().collect();
    let mut strip = Strip { in_block: false, quote: None };
    let mut code: Vec<String> = Vec::with_capacity(lines.len());
    for l in &lines {
        code.push(strip_rust(l, &mut strip));
    }
    let mut depth_before = Vec::with_capacity(lines.len());
    let mut depth_after = Vec::with_capacity(lines.len());
    let mut d = 0i32;
    for c in &code {
        depth_before.push(d);
        d += brace_delta(c);
        depth_after.push(d);
    }

    let mut raws: Vec<Raw> = Vec::new();
    for (i, c) in code.iter().enumerate() {
        let t = c.trim();
        if t.is_empty() {
            continue;
        }
        // 去掉可见性前缀与前缀修饰词后看关键字
        let rest = strip_rust_prefix(t);
        let kind_try = if let Some(name) = kw_name(rest, "impl") {
            let nm = name.split_whitespace().next().unwrap_or("impl").to_string();
            Some((format!("impl {nm}"), SymKind::Impl, true))
        } else if let Some(name) = kw_name(rest, "fn") {
            Some((name, SymKind::Function, true))
        } else if let Some(name) = kw_name(rest, "struct") {
            Some((name, SymKind::Type, true))
        } else if let Some(name) = kw_name(rest, "enum") {
            Some((name, SymKind::Type, true))
        } else if let Some(name) = kw_name(rest, "trait") {
            Some((name, SymKind::Type, true))
        } else if let Some(name) = kw_name(rest, "mod") {
            Some((name, SymKind::Module, true))
        } else if let Some(name) = kw_name(rest, "const") {
            Some((name, SymKind::Constant, false))
        } else if let Some(name) = kw_name(rest, "static") {
            Some((name, SymKind::Constant, false))
        } else if let Some(name) = kw_name(rest, "type") {
            Some((name, SymKind::Type, false))
        } else {
            None
        };
        let Some((name, mut kind, container)) = kind_try else { continue };
        // 方法判定：fn 在 impl / trait 里就是方法
        if kind == SymKind::Function {
            let in_impl = depth_before[i] >= 1;
            if in_impl {
                kind = SymKind::Method;
            }
        }
        let name = clean_name(&name);
        if name.is_empty() {
            continue;
        }
        raws.push(Raw { name, line: i, depth: depth_before[i], kind, container });
    }
    // 枚举变体 / 结构体字段：在类型体内、深度 +1、形如 `name: Type,` 或 `Name,`
    let mut fields: Vec<Raw> = Vec::new();
    for (i, c) in code.iter().enumerate() {
        let t = c.trim();
        // 字段行只需要深度 > 0 且是「标识符: 类型」或「标识符,」开头
        if depth_before[i] == 0 || t.is_empty() {
            continue;
        }
        if let Some(pos) = t.find(':') {
            let before = t[..pos].trim().trim_start_matches("pub ");
            let before = before.trim_start_matches("pub(crate) ").trim();
            if !before.is_empty()
                && before
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || ch == '_')
                && t.contains(',')
                && !t.starts_with("let")
                && !t.contains('(')
            {
                let owner_depth = depth_before[i] - 1;
                // 属于哪个类型？交给 build_tree 按范围与深度自动归
                fields.push(Raw {
                    name: before.to_string(),
                    line: i,
                    depth: owner_depth + 1,
                    kind: SymKind::Field,
                    container: false,
                });
            }
        }
    }
    raws.extend(fields);
    raws.sort_by_key(|r| r.line);

    let end_lines: Vec<usize> = raws
        .iter()
        .map(|r| {
            if r.container {
                body_end(&depth_before, &depth_after, r.line).unwrap_or(r.line)
            } else {
                r.line
            }
        })
        .collect();
    build_tree(raws, &end_lines)
}

fn strip_rust_prefix(t: &str) -> &str {
    // 反复剥掉 `pub`、`pub(crate)`、`async`、`unsafe`、`const`（作为修饰时）、`default`、`extern "C"`
    let mut s = t.trim();
    loop {
        let old = s;
        for kw in ["pub(crate)", "pub(super)", "pub(self)", "pub", "async", "unsafe", "default", "extern"] {
            if let Some(rest) = s.strip_prefix(kw) {
                if rest.starts_with(|c: char| c == ' ' || c == '(') {
                    s = rest.trim_start();
                }
            }
        }
        // extern "C" fn
        if s.starts_with('"') {
            if let Some(end) = s[1..].find('"') {
                s = s[end + 2..].trim_start();
            }
        }
        if s == old {
            break;
        }
    }
    s
}

/// 找 `kw name`，名字截到 `(` / `<` / `{` / `:` / 空白。
fn kw_name(rest: &str, kw: &str) -> Option<String> {
    let after = rest.strip_prefix(kw)?;
    let c = after.chars().next()?;
    if !c.is_whitespace() {
        return None;
    }
    let tail = after.trim_start();
    let name: String = tail
        .chars()
        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn clean_name(s: &str) -> String {
    s.trim().trim_matches(|c: char| !c.is_alphanumeric() && c != '_').to_string()
}

// ---------------------------------------------------------------------------
// Python
// ---------------------------------------------------------------------------

fn parse_python(text: &str) -> Vec<Sym> {
    let lines: Vec<&str> = text.lines().collect();
    let mut strip = Strip { in_block: false, quote: None };
    let mut code: Vec<String> = Vec::with_capacity(lines.len());
    for l in &lines {
        code.push(strip_py(l, &mut strip));
    }
    let indent_of = |s: &str| -> usize {
        s.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum()
    };
    // 每个候选的缩进与行号
    let mut items: Vec<(usize, usize, String, SymKind)> = Vec::new();
    let mut class_indent: Option<usize> = None;
    for (i, c) in code.iter().enumerate() {
        let t = c.trim();
        if t.is_empty() {
            continue;
        }
        let ind = indent_of(c);
        let mut body = t;
        // 跳过装饰器行
        if body.starts_with('@') {
            continue;
        }
        // async def → def
        if let Some(r) = body.strip_prefix("async ") {
            body = r.trim_start();
        }
        if let Some(name) = body.strip_prefix("class ") {
            let nm: String = name
                .chars()
                .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                .collect();
            if !nm.is_empty() {
                items.push((i, ind, nm, SymKind::Type));
                class_indent = Some(ind);
            }
        } else if let Some(name) = body.strip_prefix("def ") {
            let nm: String = name
                .chars()
                .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                .collect();
            if !nm.is_empty() {
                let kind = if class_indent.map(|ci| ind > ci).unwrap_or(false) {
                    SymKind::Method
                } else if ind > 0 {
                    // 顶层没有 class 但缩进的 def：可能是嵌套函数，也算函数
                    SymKind::Function
                } else {
                    SymKind::Function
                };
                items.push((i, ind, nm, kind));
            }
        } else if ind == 0 && body.contains('=') && !body.starts_with("return") {
            let nm = body.split('=').next().unwrap_or("").trim();
            let nm = nm.trim_end_matches(':');
            if !nm.is_empty()
                && nm.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
                && nm.chars().any(|ch| ch.is_uppercase())
                && nm.chars().all(|ch| ch.is_uppercase() || ch == '_' || ch.is_numeric())
            {
                items.push((i, ind, nm.to_string(), SymKind::Constant));
            }
        } else if ind > 0
            && body.contains('=')
            && !body.starts_with("return")
            && !body.starts_with("if ")
            && !body.starts_with("for ")
        {
            // 类属性：`x = 1`（在 class 里、缩进比 class 深、且不是 self.x）
            if let Some(ci) = class_indent {
                if ind > ci && !body.starts_with("self.") {
                    let nm = body.split('=').next().unwrap_or("").trim().trim_end_matches(':');
                    if !nm.is_empty() && nm.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
                        items.push((i, ind, nm.to_string(), SymKind::Field));
                    }
                }
            }
        }
    }
    // end_line：下一个缩进 <= 自己缩进 的非空行
    let end_of = |idx: usize, ind: usize| -> usize {
        let mut k = idx + 1;
        while k < code.len() {
            let t = code[k].trim();
            if !t.is_empty() && indent_of(&code[k]) <= ind {
                return k - 1;
            }
            k += 1;
        }
        code.len().saturating_sub(1)
    };
    struct Node {
        ind: usize,
        sym: Sym,
    }
    let mut stack: Vec<Node> = Vec::new();
    let mut roots: Vec<Sym> = Vec::new();
    for (i, ind, name, kind) in items {
        let end_line = end_of(i, ind) + 1;
        let sym = Sym {
            name,
            line: i + 1,
            end_line,
            kind,
            children: Vec::new(),
        };
        while let Some(top) = stack.last() {
            if top.ind >= ind {
                let n = stack.pop().unwrap();
                if let Some(p) = stack.last_mut() {
                    p.sym.children.push(n.sym);
                } else {
                    roots.push(n.sym);
                }
            } else {
                break;
            }
        }
        stack.push(Node { ind, sym });
    }
    while let Some(n) = stack.pop() {
        if let Some(p) = stack.last_mut() {
            p.sym.children.push(n.sym);
        } else {
            roots.push(n.sym);
        }
    }
    // 栈式收尾会把子节点逆序? 保持原顺序：反转每层
    fn fix(roots: &mut Vec<Sym>) {
        roots.reverse();
        for r in roots {
            r.children.reverse();
            fix(&mut r.children);
        }
    }
    fix(&mut roots);
    roots
}

// ---------------------------------------------------------------------------
// JavaScript / TypeScript
// ---------------------------------------------------------------------------

fn parse_js(text: &str) -> Vec<Sym> {
    let lines: Vec<&str> = text.lines().collect();
    let mut strip = Strip { in_block: false, quote: None };
    let mut code: Vec<String> = Vec::with_capacity(lines.len());
    for l in &lines {
        code.push(strip_c_like(l, &mut strip));
    }
    let mut depth_before = Vec::with_capacity(lines.len());
    let mut depth_after = Vec::with_capacity(lines.len());
    let mut d = 0i32;
    for c in &code {
        depth_before.push(d);
        d += brace_delta(c);
        depth_after.push(d);
    }
    let mut raws: Vec<Raw> = Vec::new();
    for (i, c) in code.iter().enumerate() {
        let t = c.trim();
        if t.is_empty() {
            continue;
        }
        let mut body = t;
        // 剥掉 export / default / async / static / public/private/protected
        loop {
            let old = body;
            for kw in ["export", "default", "async", "static", "public", "private", "protected", "readonly", "abstract"] {
                if let Some(r) = body.strip_prefix(kw) {
                    if r.starts_with(|ch: char| ch.is_whitespace()) {
                        body = r.trim_start();
                    }
                }
            }
            if body == old {
                break;
            }
        }
        let mut matched: Option<(String, SymKind, bool)> = None;
        if let Some(r) = body.strip_prefix("function ") {
            let nm: String = r.chars().take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '$').collect();
            if !nm.is_empty() {
                matched = Some((nm, SymKind::Function, true));
            }
        } else if body.starts_with("class ") {
            let r = &body[6..];
            let nm: String = r.chars().take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '$').collect();
            if !nm.is_empty() {
                matched = Some((nm, SymKind::Type, true));
            }
        } else if body.starts_with("interface ") || body.starts_with("enum ") || body.starts_with("type ") {
            let kw = body.split_whitespace().next().unwrap_or("");
            let r = body[kw.len()..].trim_start();
            let nm: String = r.chars().take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '$').collect();
            if !nm.is_empty() {
                matched = Some((nm, SymKind::Type, kw != "type"));
            }
        } else if body.starts_with("const ") || body.starts_with("let ") || body.starts_with("var ") {
            let kw = if body.starts_with("const ") { 6 } else { 4 };
            let r = body[kw..].trim_start();
            let nm: String = r.chars().take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '$').collect();
            if !nm.is_empty() {
                let after = r[nm.len()..].trim_start();
                if after.starts_with('=') && (after.contains("=>") || after.contains("function")) {
                    matched = Some((nm, SymKind::Function, true));
                } else {
                    let upper = nm.chars().all(|ch| ch.is_uppercase() || ch == '_' || ch.is_numeric());
                    matched = Some((nm, if upper { SymKind::Constant } else { SymKind::Variable }, false));
                }
            }
        }
        if matched.is_none() {
            // 类里面的方法：`name(args) {` / `get name() {` / `name = (a) => {`
            if depth_before[i] >= 1 && body.contains('(') && body.contains(')') {
                let head: String = body.chars().take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '$').collect();
                if !head.is_empty() && !matches!(head.as_str(), "if" | "for" | "while" | "switch" | "catch" | "return" | "new") {
                    let after_head = body[head.len()..].trim_start();
                    if after_head.starts_with('(') && (body.contains("){") || body.trim_end().ends_with('{') || after_head.contains(") {")) {
                        matched = Some((head, SymKind::Method, true));
                    }
                }
            }
        }
        if let Some((name, kind, container)) = matched {
            raws.push(Raw { name, line: i, depth: depth_before[i], kind, container });
        }
    }
    raws.sort_by_key(|r| r.line);
    let end_lines: Vec<usize> = raws
        .iter()
        .map(|r| {
            if r.container {
                body_end(&depth_before, &depth_after, r.line).unwrap_or(r.line)
            } else {
                r.line
            }
        })
        .collect();
    build_tree(raws, &end_lines)
}

// ---------------------------------------------------------------------------
// 其它语言：平铺（退化为平铺，不硬撑）
// ---------------------------------------------------------------------------

fn parse_flat(text: &str) -> Vec<Sym> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        let lower = t.to_lowercase();
        let hit = lower.starts_with("function ")
            || lower.starts_with("def ")
            || lower.starts_with("class ")
            || lower.starts_with("fn ")
            || lower.starts_with("pub fn ")
            || lower.starts_with("void ")
            || lower.starts_with("public ")
            || lower.starts_with("private ");
        if hit {
            let name: String = t.chars().take(60).collect();
            out.push(Sym {
                name,
                line: i + 1,
                end_line: i + 1,
                kind: SymKind::Function,
                children: Vec::new(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn rust_impl_methods_and_struct_fields() {
        let src = r#"
pub struct Doc {
    pub path: String,
    dirty: bool,
}

impl Doc {
    pub fn load(p: &str) -> Self {
        Self { path: p.to_string(), dirty: false }
    }
    fn save(&mut self) {
        self.dirty = false;
    }
}

const MAX: usize = 10;
fn top_level() {}
"#;
        let (syms, src_kind) = parse_symbols(Path::new("a.rs"), src);
        assert_eq!(src_kind, SymSource::Tree);
        let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"Doc"), "{names:?}");
        assert!(names.contains(&"MAX"), "{names:?}");
        assert!(names.contains(&"top_level"), "{names:?}");
        let doc = syms.iter().find(|s| s.name == "Doc").unwrap();
        let fields: Vec<&str> = doc.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(fields, vec!["path", "dirty"], "结构体字段要在 Doc 下面");
        let imp = syms.iter().find(|s| s.name.starts_with("impl Doc")).unwrap();
        let methods: Vec<&str> = imp.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(methods, vec!["load", "save"]);
        // fn 在 impl 里算方法
        assert!(imp.children.iter().all(|c| c.kind == SymKind::Method));
        let top = syms.iter().find(|s| s.name == "top_level").unwrap();
        assert_eq!(top.kind, SymKind::Function);
        assert_eq!(top.line, 17);
    }

    #[test]
    fn python_class_methods_and_constants() {
        let src = "LIMIT = 3\n\nclass Box:\n    size = 0\n    def open(self):\n        pass\n    def close(self):\n        pass\n\ndef helper():\n    pass\n";
        let (syms, _) = parse_symbols(Path::new("a.py"), src);
        let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"LIMIT") && names.contains(&"Box") && names.contains(&"helper"), "{names:?}");
        let b = syms.iter().find(|s| s.name == "Box").unwrap();
        let kids: Vec<&str> = b.children.iter().map(|c| c.name.as_str()).collect();
        assert!(kids.contains(&"open") && kids.contains(&"close"), "{kids:?}");
        assert!(b.children.iter().any(|c| c.kind == SymKind::Method));
    }

    #[test]
    fn js_class_and_function() {
        let src = "function greet(name) {\n  return name;\n}\n\nclass Store {\n  load() {\n    return 1;\n  }\n  save(x) {\n    return x;\n  }\n}\n\nconst VERSION = \"1\";\n";
        let (syms, _) = parse_symbols(Path::new("a.js"), src);
        let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"greet") && names.contains(&"Store") && names.contains(&"VERSION"), "{names:?}");
        let st = syms.iter().find(|s| s.name == "Store").unwrap();
        let kids: Vec<&str> = st.children.iter().map(|c| c.name.as_str()).collect();
        assert!(kids.contains(&"load") && kids.contains(&"save"), "{kids:?}");
    }

    #[test]
    fn cursor_key_picks_deepest_containing_symbol() {
        let src = "struct A {\n    x: i32,\n}\n\nimpl A {\n    fn f(&self) {\n        let a = 1;\n    }\n}\n";
        let (syms, _) = parse_symbols(Path::new("a.rs"), src);
        // 第 7 行在 impl A → f 里面
        let k = cursor_key(&syms, 7, "").expect("第 7 行该在某个符号里");
        let imp = syms.iter().position(|s| s.name.starts_with("impl A")).unwrap();
        assert_eq!(k, format!("{imp}.0"), "要取最深的那个（方法 f），不是外层的 impl");
        // 第 4 行是空行，不属于任何符号（结构体只到第 3 行）
        assert!(cursor_key(&syms, 4, "").is_none());
    }

    #[test]
    fn filter_keeps_parent_of_matching_child() {
        let src = "impl A {\n    fn load(&self) {}\n    fn save(&self) {}\n}\n";
        let (syms, _) = parse_symbols(Path::new("a.rs"), src);
        let imp = &syms[0];
        assert!(sym_visible(imp, "load"), "孩子命中，父节点要保留");
        assert!(!sym_visible(imp, "zzz"));
    }
}

