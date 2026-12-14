//! Local hints for resolving a short follow-up, never a grant. Exact names,
//! ordinals, explicit references and earlier citations remain authoritative.
//! Otherwise new work should not inherit an attachment merely by proximity.
use super::{Kind, any, kind};

// Group short CJK cues by meaning rather than by example conversation.
fn contains(q: &str, terms: &str) -> bool {
    terms.split_ascii_whitespace().any(|t| q.contains(t))
}

pub(super) fn creation(q: &str) -> bool {
    // A request to produce a file does not identify an input of that type.
    !q.contains('.')
        && (contains(q, "生成一 新建 新做一 画一 帮我画 做个 写一 写个 创建")
            || any(
                q,
                &["create a ", "generate a ", "write a ", "draw a ", "make a "],
            ))
        && !contains(
            q,
            "根据 用这 按这 参考 之前 刚才 刚刚 前面 我发 我传 上传 这个 上述 原来 原图 附件 已有 从中 里面 改写 重写 改成 接着",
        )
        && !any(
            q,
            &[
                "my ", "from ", "based on", "this ", "using ", "above", "attached", "previous",
            ],
        )
}

pub(super) fn comparison(q: &str, attached: bool, material: bool) -> bool {
    if contains(q, "所有附件 所有文件 前后两 两张 两份")
        || any(
            q,
            &[
                "all files",
                "both of them",
                "compare them",
                "compare these",
                "compare those",
            ],
        )
    {
        return true;
    }
    // "比较两种算法" does not ask to compare the last two uploads.
    let contrast = contains(q, "对比 比较 区别 一起 上述 分别 compare both difference");
    contrast
        && (attached
            || material
            || contains(
                q,
                "它们 这两 那两 两者 上面 之前 刚才 前后 earlier previous",
            )
            || matches!(
                q.trim().trim_end_matches(['?', '？', '。', '!', '！']),
                "对比一下"
                    | "比较一下"
                    | "区别呢"
                    | "有什么区别"
                    | "有什么不同"
                    | "差别呢"
                    | "compare"
                    | "what's the difference"
            ))
}

pub(super) fn negative(q: &str) -> bool {
    // A subsequent positive clause, e.g. "只看前面的照片", can select a
    // different file. An explicit selection is handled separately.
    let mut rejected = false;
    for clause in q.split(['？', '?', ',', '，', '。', '；', ';', '\n']) {
        let c = clause.trim();
        let subject = contains(
            c,
            "附件 照片 图片 文档 文件 资料 上次 上一 刚才 之前 前面 上面 刚刚 截图 这张 那张 这份 那份 录音 视频 表格",
        ) || any(
            c,
            &[
                "previous ",
                "last ",
                "photo",
                "picture",
                "image",
                "attachment",
                "file",
            ],
        );
        if !subject {
            continue;
        }
        if contains(
            c,
            "不看 别看 不用 不参考 忽略 不要看 别用 不使用 不要用 无关 跳过 拒绝 排除 禁止",
        ) || any(c, &["ignore ", "without ", "don't use ", "skip "])
        {
            if !contains(c, "只看 只用 改用 改看 仅看 只参考") {
                rejected = true;
            }
        } else {
            return false;
        }
    }
    rejected
}

pub(super) fn continues(q: &str) -> bool {
    let stem = q
        .split(['？', '?', '。', '！', '!', '，', ','])
        .next()
        .unwrap_or_default()
        .trim();
    if contains(q, "接着 再说 改成 再改 刚才 补充 然后呢 刚刚 前面说的")
        || any(q, &["as above", "as before"])
    {
        return true;
    }
    let count = stem.chars().count();
    if count > 72 {
        return false;
    }
    if count <= 18
        && (stem.ends_with('呢')
            || matches!(
                stem,
                "为什么"
                    | "为何"
                    | "怎么回事"
                    | "什么意思"
                    | "怎么看"
                    | "详细解释一下"
                    | "再详细点"
                    | "请继续"
                    | "如何理解"
                    | "上面写了什么"
                    | "总结一下"
                    | "why"
                    | "explain"
                    | "more"
                    | "how so"
            ))
    {
        return true;
    }
    let prefixes = "继续 那 这个 这种 这里 这要 其中 能再 再看 它 这些 所说的 具体 所以 还要 为什么会这样 为什么是 几点 在哪 怎么去 还有吗 写的什么 解读一下 读一下 翻译一下 里面 哪个 有几 一共多少 看清 还有什么 有没有写 上面写 第几 第一个 第二个 原来那个 详细点 再仔细 重新看 再读一遍 能不能看 请再看";
    prefixes
        .split_ascii_whitespace()
        .any(|x| stem.starts_with(x))
        || [
            "continue",
            "and ",
            "then ",
            "what about ",
            "where is it",
            "when is it",
            "how about ",
            "what time",
            "why is it",
            "why does it",
            "what does it",
            "what's in it",
            "what is in it",
            "which one",
            "can you read",
            "read it",
            "explain it",
            "tell me more",
            "translate it",
            "summarize it",
        ]
        .iter()
        .any(|x| stem.starts_with(x))
}

pub(super) fn relevant(q: &str, name: &str, mime: &str, excerpt: &str) -> bool {
    let category = kind(name, mime);
    // Questions about a computed property often share no words with the
    // source cells ("which value is largest?" vs. a column of numbers).
    let numerical = category == Some(Kind::Sheet)
        && (contains(
            q,
            "求和 数值 多少行 多少列 分组 排序 汇总 均值 平均数 中位数 总计 合计 最大值 最小值 标准差 方差 总量 筛选 统计值 缺失值 重复值 区间 行数 列数 多少条 average median mean maximum minimum stdev largest smallest outlier",
        ) || (q.contains('最') && contains(q, "哪 是 多少 几")));
    let visual = category == Some(Kind::Picture)
        && (contains(
            q,
            "角度 左上 右上 左下 右下 左边 右边 左侧 右侧 左面 右面 中间的 上方 下方 颜色 背景 裁剪 构图 画面 图案 看得清 放大 镜头 拍摄 识别 色块 color colour background crop",
        ) || any(
            q,
            &[
                "on the left",
                "on the right",
                "left side",
                "right side",
                "upper left",
                "upper right",
                "bottom right",
                "bottom left",
                "top left",
                "top right",
                "in the middle",
                "zoom in",
            ],
        ));
    let indexed = (contains(q, "第 最后 倒数")
        && contains(q, "行 列 段 题 章 小节 条数据 列名 小题 分钟 秒 帧"))
        || any(
            q,
            &[
                "line ",
                "row ",
                "column ",
                "paragraph ",
                "chapter ",
                "slide ",
            ],
        );
    numerical || visual || indexed || agent_domain::relevance(q, name, excerpt) >= 4
}
