//! 外部改动审阅用的行级并排对比：纯函数，不碰界面与文件，能直接单测。
//! 左 = 编辑器里的版本（我这边），右 = 磁盘上的版本（外部改过的）。
//!
//! 为什么不用 `git diff`：git diff 比的是「工作区 vs HEAD」，这里要比的是
//! 「磁盘新版本 vs 编辑器里的版本」两份文本，git 算不出这个。所以对齐自己算，
//! 配色与等宽 12 号字沿用底部 git diff 面板那一套，不引新依赖。

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DiffCell {
    /// 行号（1 起，按各自版本数）
    pub(crate) no: usize,
    /// 行文本（不含换行）
    pub(crate) text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DiffKind {
    /// 两边一样
    Same,
    /// 同一位置两边都有、内容不同（左是被换掉的那行，右是换上的那行）
    Changed,
    /// 只在编辑器版本里有
    LeftOnly,
    /// 只在磁盘版本里有
    RightOnly,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SideRow {
    pub(crate) left: Option<DiffCell>,
    pub(crate) right: Option<DiffCell>,
    pub(crate) kind: DiffKind,
}

/// 折叠后给界面画的行：改动附近留 `context` 行上下文，中间大段没改的收成一条 Gap(N)。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ShowRow {
    Pair(SideRow),
    Gap(usize),
}

/// 展开时缓存的审阅结果：路径 + 两边文本指纹 + 折叠后的行。
/// 指纹没变就直接用，不每帧重算；文件或磁盘内容一变指纹就变，自动重算。
pub(crate) struct ReviewCache {
    pub(crate) path: std::path::PathBuf,
    pub(crate) key: (u64, u64),
    pub(crate) rows: Vec<ShowRow>,
}

fn cell(no: usize, text: &str) -> DiffCell {
    DiffCell {
        no,
        text: text.to_string(),
    }
}

/// 把两份文本按行对齐成并排对比的行。
/// 先掐掉相同的前缀与后缀，剩下的中间段用最长公共子序列对齐（改动通常只有几行，中间段很短）；
/// 连续的一段「左边有、右边有」配成同一行的 Changed，配不上的单独成行（左删或右增）。
/// 中间段行数乘积超过 4,000,000（整篇重写那种）就不硬算，按位并排标 Changed。
pub(crate) fn diff_side_by_side(left_text: &str, right_text: &str) -> Vec<SideRow> {
    let a: Vec<&str> = left_text.lines().collect();
    let b: Vec<&str> = right_text.lines().collect();
    let mut pre = 0usize;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0usize;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    let mut rows: Vec<SideRow> = Vec::new();
    for i in 0..pre {
        rows.push(SideRow {
            left: Some(cell(i + 1, a[i])),
            right: Some(cell(i + 1, b[i])),
            kind: DiffKind::Same,
        });
    }
    let am = &a[pre..a.len() - suf];
    let bm = &b[pre..b.len() - suf];
    if !am.is_empty() || !bm.is_empty() {
        if am.len().saturating_mul(bm.len()) <= 4_000_000 {
            let (n, m) = (am.len(), bm.len());
            let w = m + 1;
            // dp[i][j] = am[i..] 与 bm[j..] 的最长公共子序列长度
            let mut dp = vec![0u32; (n + 1) * w];
            for i in (0..n).rev() {
                for j in (0..m).rev() {
                    dp[i * w + j] = if am[i] == bm[j] {
                        dp[(i + 1) * w + j + 1] + 1
                    } else {
                        dp[(i + 1) * w + j].max(dp[i * w + j + 1])
                    };
                }
            }
            // 回溯出操作序列：0=相同，1=只左，2=只右
            let mut ops: Vec<(u8, usize, usize)> = Vec::new();
            let (mut i, mut j) = (0usize, 0usize);
            while i < n && j < m {
                if am[i] == bm[j] {
                    ops.push((0, i, j));
                    i += 1;
                    j += 1;
                } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
                    ops.push((1, i, j));
                    i += 1;
                } else {
                    ops.push((2, i, j));
                    j += 1;
                }
            }
            while i < n {
                ops.push((1, i, j));
                i += 1;
            }
            while j < m {
                ops.push((2, i, j));
                j += 1;
            }
            // 连续的删/增配成同一行的 Changed，剩的单独成行
            let mut k = 0usize;
            while k < ops.len() {
                let (op, ai, bj) = ops[k];
                if op == 0 {
                    rows.push(SideRow {
                        left: Some(cell(pre + ai + 1, am[ai])),
                        right: Some(cell(pre + bj + 1, bm[bj])),
                        kind: DiffKind::Same,
                    });
                    k += 1;
                    continue;
                }
                let mut dels: Vec<usize> = Vec::new();
                let mut ins: Vec<usize> = Vec::new();
                while k < ops.len() && ops[k].0 != 0 {
                    if ops[k].0 == 1 {
                        dels.push(ops[k].1);
                    } else {
                        ins.push(ops[k].2);
                    }
                    k += 1;
                }
                let pairs = dels.len().min(ins.len());
                for t in 0..pairs {
                    rows.push(SideRow {
                        left: Some(cell(pre + dels[t] + 1, am[dels[t]])),
                        right: Some(cell(pre + ins[t] + 1, bm[ins[t]])),
                        kind: DiffKind::Changed,
                    });
                }
                for &di in &dels[pairs..] {
                    rows.push(SideRow {
                        left: Some(cell(pre + di + 1, am[di])),
                        right: None,
                        kind: DiffKind::LeftOnly,
                    });
                }
                for &ii in &ins[pairs..] {
                    rows.push(SideRow {
                        left: None,
                        right: Some(cell(pre + ii + 1, bm[ii])),
                        kind: DiffKind::RightOnly,
                    });
                }
            }
        } else {
            // 整篇重写：不硬算 O(n×m)，按位并排，多出来的单独成行
            let pairs = am.len().min(bm.len());
            for t in 0..pairs {
                rows.push(SideRow {
                    left: Some(cell(pre + t + 1, am[t])),
                    right: Some(cell(pre + t + 1, bm[t])),
                    kind: DiffKind::Changed,
                });
            }
            for t in pairs..am.len() {
                rows.push(SideRow {
                    left: Some(cell(pre + t + 1, am[t])),
                    right: None,
                    kind: DiffKind::LeftOnly,
                });
            }
            for t in pairs..bm.len() {
                rows.push(SideRow {
                    left: None,
                    right: Some(cell(pre + t + 1, bm[t])),
                    kind: DiffKind::RightOnly,
                });
            }
        }
    }
    for k in 0..suf {
        let ai = a.len() - suf + k;
        let bi = b.len() - suf + k;
        rows.push(SideRow {
            left: Some(cell(ai + 1, a[ai])),
            right: Some(cell(bi + 1, b[bi])),
            kind: DiffKind::Same,
        });
    }
    rows
}

/// 只留改动附近 `context` 行上下文，中间大段连续的 Same 收成一条 Gap(N)。
/// 两边完全一样时返回一条 Gap(总行数)（界面上会显示「中间 N 行没改」）。
pub(crate) fn collapse_same(rows: &[SideRow], context: usize) -> Vec<ShowRow> {
    let n = rows.len();
    let mut keep = vec![false; n];
    for (i, r) in rows.iter().enumerate() {
        if r.kind != DiffKind::Same {
            let lo = i.saturating_sub(context);
            let hi = (i + context + 1).min(n);
            for k in lo..hi {
                keep[k] = true;
            }
        }
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        if keep[i] {
            out.push(ShowRow::Pair(rows[i].clone()));
            i += 1;
        } else {
            let start = i;
            while i < n && !keep[i] {
                i += 1;
            }
            out.push(ShowRow::Gap(i - start));
        }
    }
    out
}
