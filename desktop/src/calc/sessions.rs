//! 會話表格的階層、排序與工作目錄。規則和原版的 `session-utils.js`、`app.js` 相同。

use super::time;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
};
use token_usage_insights::{
    handlers::SessionSummary,
    reporting::{AgentBreakdown, DaySummary},
};

/// 完整的身分：工具、來源、資料夾、會話、上層。子代理的編號可能和別的會話相同。
pub type Key<'a> = [&'a str; 5];

pub fn key(session: &SessionSummary) -> Key<'_> {
    [
        &session.assistant_type,
        &session.source_kind,
        session.source_dir_key.as_deref().unwrap_or_default(),
        &session.session_id,
        session.parent_session_id.as_deref().unwrap_or_default(),
    ]
}

pub type Owned = [String; 5];

/// 可以跨報表保存的 [`Key`]。
pub fn owned(session: &SessionSummary) -> Owned {
    key(session).map(str::to_owned)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum By {
    Name,
    Agent,
    Model,
    Turns,
    Input,
    Output,
    Reasoning,
    Cache,
    Total,
    Cost,
    Duration,
    Time,
    Cwd,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sort {
    pub by: By,
    pub rising: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            by: By::Time,
            rising: false,
        }
    }
}

impl Sort {
    /// 數字先由大到小，文字與時間先由小到大；再點一次反過來。
    pub fn pick(&mut self, by: By) {
        self.rising = if self.by == by {
            !self.rising
        } else {
            matches!(by, By::Name | By::Agent | By::Model | By::Time | By::Cwd)
        };
        self.by = by;
    }

    fn compare(self, a: &SessionSummary, b: &SessionSummary) -> Ordering {
        let text = |of: fn(&SessionSummary) -> &str| natural(of(a), of(b));
        let number = |of: fn(&SessionSummary) -> u64| of(a).cmp(&of(b));
        let order = match self.by {
            By::Name => text(|session| &session.session_name),
            By::Agent => text(|session| &session.assistant_type),
            By::Model => text(|session| &session.model),
            By::Cwd => text(|session| &session.cwd),
            By::Turns => number(|session| session.max_turn_no.into()),
            By::Input => number(|session| session.total_input_tokens),
            By::Output => number(|session| session.total_output_tokens),
            By::Reasoning => number(|session| session.total_reasoning_tokens),
            By::Cache => number(|session| session.total_cache_read_tokens),
            By::Total => number(|session| session.total_tokens),
            By::Duration => number(|session| session.duration_ms),
            By::Cost => a.cost_usd.total_cmp(&b.cost_usd),
            By::Time => time::parse(&a.timestamp).cmp(&time::parse(&b.timestamp)),
        };
        if self.rising { order } else { order.reverse() }
    }
}

/// 不分大小寫，連續的數字以大小比較，所以 `9` 在 `10` 前面。
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let (Some(x), Some(y)) = (left.peek().copied(), right.peek().copied()) else {
            let rest = left.peek().is_some().cmp(&right.peek().is_some());
            return rest.then_with(|| a.cmp(b));
        };
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits = |text: &mut std::iter::Peekable<std::str::Chars>| {
                let mut out = String::new();
                while let Some(digit) = text.next_if(char::is_ascii_digit) {
                    out.push(digit);
                }
                out.trim_start_matches('0').to_owned()
            };
            let (x, y) = (digits(&mut left), digits(&mut right));
            x.len().cmp(&y.len()).then_with(|| x.cmp(&y))
        } else {
            left.next();
            right.next();
            x.to_lowercase().cmp(y.to_lowercase())
        };
        if order.is_ne() {
            return order;
        }
    }
}

/// 表格的一列。
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// 第幾個會話。
    pub ix: usize,
    pub depth: usize,
    /// 上層是第幾個會話；上層不在表格裡時是 `None`。
    pub parent: Option<usize>,
    /// 整個家族最上層的那一個，滑過時一起變色。
    pub root: usize,
}

/// 子代理排在上層的正下方，同一層照目前的排序。
pub fn rows(sessions: &[SessionSummary], shown: &[usize], sort: Sort) -> Vec<Row> {
    let mut nodes = shown.to_vec();
    nodes.sort_by(|&a, &b| sort.compare(&sessions[a], &sessions[b]));
    let by_key: HashMap<Key, usize> = nodes.iter().map(|&ix| (key(&sessions[ix]), ix)).collect();
    // 上層也可能是別人的子代理，這時只有一個候選才算數。
    let mut candidates: HashMap<[&str; 4], Vec<usize>> = HashMap::new();
    for &ix in &nodes {
        let [agent, kind, folder, id, _] = key(&sessions[ix]);
        let same = candidates.entry([agent, kind, folder, id]).or_default();
        same.push(ix);
    }
    let parent = |ix: usize| {
        let [agent, kind, folder, _, parent] = key(&sessions[ix]);
        if parent.is_empty() {
            return None;
        }
        let found = by_key.get(&[agent, kind, folder, parent, ""]).copied();
        found
            .or_else(
                || match candidates.get(&[agent, kind, folder, parent])?[..] {
                    [only] => Some(only),
                    _ => None,
                },
            )
            .filter(|&found| found != ix)
    };
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    for &ix in &nodes {
        match parent(ix) {
            Some(parent) => children.entry(parent).or_default().push(ix),
            None => roots.push(ix),
        }
    }
    let mut out = Vec::with_capacity(nodes.len());
    let mut seen = vec![false; sessions.len()];
    // 上層互相指來指去的記錄沒有最外層，最後再從排在最前面的開始。
    for root in roots.into_iter().chain(nodes.iter().copied()) {
        let mut waiting = vec![(root, 0, None)];
        while let Some((ix, depth, parent)) = waiting.pop() {
            if std::mem::replace(&mut seen[ix], true) {
                continue;
            }
            out.push(Row {
                ix,
                depth,
                parent,
                root,
            });
            let below = children.get(&ix).map_or(&[][..], Vec::as_slice);
            waiting.extend(
                below
                    .iter()
                    .rev()
                    .map(|&child| (child, depth + 1, Some(ix))),
            );
        }
    }
    out
}

/// 篩選之後重新加總。
pub fn summary<'a>(sessions: impl Iterator<Item = &'a SessionSummary>) -> DaySummary {
    let mut sum = DaySummary::default();
    for session in sessions {
        sum.total_sessions += 1;
        sum.total_tokens += session.total_tokens;
        sum.total_input_tokens += session.total_input_tokens;
        sum.total_output_tokens += session.total_output_tokens;
        sum.total_cache_read_tokens += session.total_cache_read_tokens;
        sum.total_cache_write_tokens += session.total_cache_write_tokens;
        sum.total_reasoning_tokens += session.total_reasoning_tokens;
        // 記錄檔的數字可能大得不合理。
        sum.total_duration_ms = sum.total_duration_ms.saturating_add(session.duration_ms);
        sum.total_requests = sum.total_requests.saturating_add(session.total_requests);
        sum.total_cost_usd += session.cost_usd;
        sum.estimated_cost_usd += session.estimated_cost_usd;
        sum.unpriced_tokens += session.unpriced_tokens;
    }
    sum
}

pub fn agents<'a>(
    sessions: impl Iterator<Item = &'a SessionSummary>,
) -> BTreeMap<String, AgentBreakdown> {
    let mut agents: BTreeMap<String, AgentBreakdown> = BTreeMap::new();
    for session in sessions {
        let agent = agents.entry(session.assistant_type.clone()).or_default();
        agent.total_sessions += 1;
        agent.total_tokens += session.total_tokens;
        agent.total_input_tokens += session.total_input_tokens;
        agent.total_output_tokens += session.total_output_tokens;
        agent.total_cache_read_tokens += session.total_cache_read_tokens;
        agent.total_reasoning_tokens += session.total_reasoning_tokens;
        agent.total_cost_usd += session.cost_usd;
        agent.estimated_cost_usd += session.estimated_cost_usd;
        agent.unpriced_tokens += session.unpriced_tokens;
    }
    agents
}

fn is_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// 去掉重複與結尾的分隔符號，同一個資料夾才不會出現兩次。
fn clean(path: &str) -> String {
    let path = path.trim();
    let windows = is_drive(path) || path.contains('\\');
    let mark = if windows { '\\' } else { '/' };
    let is_mark = |c: char| c == '/' || (windows && c == '\\');
    // 網路上的資料夾以兩個反斜線開頭。
    let share = windows && path.starts_with("\\\\");
    let mut out = String::with_capacity(path.len());
    if share {
        out.push('\\');
    }
    for c in path.chars() {
        if !is_mark(c) {
            out.push(c);
        } else if !out.ends_with(mark) || (share && out.len() == 1) {
            out.push(mark);
        }
    }
    let root = if is_drive(&out) { 3 } else { 1 };
    while out.len() > root && out.ends_with(mark) {
        out.pop();
    }
    out
}

/// 比對用的寫法。Windows 的路徑不分大小寫。
pub fn folder(path: &str) -> String {
    let path = clean(path);
    if is_drive(&path) {
        path.to_lowercase()
    } else {
        path
    }
}

/// 把家目錄縮寫成 `~`。
pub fn short(path: &str, home: &str) -> String {
    let (path, home) = (clean(path), clean(home));
    if home.is_empty() || !folder(&path).starts_with(&folder(&home)) {
        return path;
    }
    match path.get(home.len()..) {
        Some("") => "~".into(),
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path,
    }
}

/// 出現過的工作目錄：比對用的寫法與顯示的文字，依名稱排序。
pub fn folders(sessions: &[SessionSummary], home: &str) -> Vec<(String, String)> {
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for session in sessions {
        let folder = folder(&session.cwd);
        if !folder.is_empty() {
            let name = || short(&session.cwd, home);
            found.entry(folder).or_insert_with(name);
        }
    }
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_by(|a, b| natural(&a.1, &b.1));
    found
}

/// 網址裡的工作目錄：完整路徑、`~` 開頭，或只有一個目錄符合的結尾。
pub fn find_folder(folders: &[(String, String)], wanted: &str, home: &str) -> Option<String> {
    let wanted = match wanted.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            format!("{}{rest}", clean(home))
        }
        _ => wanted.to_string(),
    };
    let key = folder(&wanted);
    if folders.iter().any(|(id, _)| *id == key) {
        return Some(key);
    }
    let end = clean(&wanted).to_lowercase();
    let matches = |path: &str| {
        let path = path.to_lowercase();
        // 要從一層目錄的開頭算起，`insights` 不可以符合 `my-insights`。
        path.strip_suffix(&end)
            .is_some_and(|before| before.is_empty() || before.ends_with(['/', '\\']))
    };
    let mut found = folders
        .iter()
        .filter(|(id, shown)| matches(id) || matches(shown));
    match (found.next(), found.next()) {
        (Some((id, _)), None) if !end.is_empty() => Some(id.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, parent: &str, time: u32) -> SessionSummary {
        SessionSummary {
            session_id: id.into(),
            session_name: id.into(),
            assistant_type: "codex".into(),
            source_kind: "codex-cli".into(),
            source_dir_key: None,
            device_id: None,
            cwd: String::new(),
            model: "gpt".into(),
            total_tokens: 10,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_cache_read_tokens: 0,
            total_cache_write_tokens: 0,
            total_reasoning_tokens: 0,
            max_turn_no: 1,
            timestamp: format!("2026-12-23T00:{time:02}:00Z"),
            duration_ms: 0,
            total_requests: 0,
            cost_usd: 0.5,
            estimated_cost_usd: 0.0,
            unpriced_tokens: 0,
            parent_session_id: (!parent.is_empty()).then(|| parent.into()),
            agent_nickname: None,
            agent_role: None,
            reasoning_effort: None,
        }
    }

    fn outline(sessions: &[SessionSummary], sort: Sort) -> Vec<String> {
        let all: Vec<_> = (0..sessions.len()).collect();
        let name = |row: &Row| format!("{}{}", "-".repeat(row.depth), sessions[row.ix].session_id);
        rows(sessions, &all, sort).iter().map(name).collect()
    }

    #[test]
    fn a_folder_can_be_named_by_its_end() {
        let folders = ["/home/me/work/insights", "/home/me/my-insights", "/srv/web"];
        let folders: Vec<_> = folders
            .map(|path| (folder(path), short(path, "/home/me")))
            .into();
        let find = |text| find_folder(&folders, text, "/home/me");
        let insights = Some("/home/me/work/insights".to_string());
        for text in [
            "/home/me/work/insights/",
            "~/work/insights",
            "insights",
            "Work/Insights",
        ] {
            assert_eq!(find(text), insights, "{text}");
        }
        for text in ["sights", "nowhere", "/", ""] {
            assert_eq!(find(text), None, "{text}");
        }
    }

    #[test]
    fn children_follow_their_parent_in_any_order() {
        let sessions = [
            session("old", "", 1),
            session("child", "old", 5),
            session("new", "", 9),
            session("grandchild", "child", 7),
            session("second", "old", 8),
            session("orphan", "gone", 3),
        ];
        let sort = Sort::default();
        assert_eq!(
            outline(&sessions, sort),
            ["new", "orphan", "old", "-second", "-child", "--grandchild"]
        );
        let sort = Sort {
            by: By::Name,
            rising: true,
        };
        assert_eq!(
            outline(&sessions, sort),
            ["new", "old", "-child", "--grandchild", "-second", "orphan"]
        );
        // 上層被篩掉時，子代理變成最外層。
        let row = &rows(&sessions, &[1, 3], Sort::default())[0];
        assert_eq!((row.ix, row.depth, row.root), (1, 0, 1));
    }

    #[test]
    fn sessions_that_point_at_each_other_still_appear_once() {
        let sessions = [
            session("a", "b", 1),
            session("b", "a", 2),
            session("c", "c", 3),
        ];
        assert_eq!(outline(&sessions, Sort::default()), ["c", "b", "-a"]);
    }

    #[test]
    fn numbers_start_with_the_largest() {
        let mut sort = Sort::default();
        sort.pick(By::Cost);
        assert!(!sort.rising);
        sort.pick(By::Cost);
        assert!(sort.rising);
        sort.pick(By::Cwd);
        assert!(sort.rising);
        assert_eq!(natural("Session 9", "session 10"), Ordering::Less);
        assert_eq!(natural("b", "A"), Ordering::Greater);
        assert_eq!(natural("a", "a1"), Ordering::Less);
    }

    #[test]
    fn folders_are_cleaned_and_shortened() {
        let home = "/Users/evan";
        assert_eq!(short("/Users/evan//Projects/", home), "~/Projects");
        assert_eq!(short("/Users/evan", home), "~");
        assert_eq!(short("/Users/evan2/x", home), "/Users/evan2/x");
        assert_eq!(short(r"C:\Users\Evan\Code\", r"c:\users\evan"), r"~\Code");
        assert_eq!(folder("C:/Work//App/"), r"c:\work\app");
        assert_eq!(folder(r"\\nas\share\"), r"\\nas\share");
        assert_eq!((folder("/"), folder(" ")), ("/".into(), "".into()));
    }
}
