// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! Commit DAG 分析：Head 计算、祖先/后代判断、并行提交检测。
//! 不使用共享 current.json，通过扫描全部 Commit 计算（方案 §5.3）。

use std::collections::{HashMap, HashSet, VecDeque};

use crate::models::CommitInfo;

/// 节点状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeState {
    /// 其 parent_ids 引用的 Commit 尚未全部同步到本机，暂缓判定。
    PendingParents,
    /// 依赖齐备，可参与 Head 判定。
    Complete,
}

/// DAG 节点。
#[derive(Debug, Clone)]
pub struct GraphNode {
    /// 节点对应的提交。
    pub commit: CommitInfo,
    /// 节点状态。
    pub state: NodeState,
    /// 是否被其他已知 Commit 作为父版本引用。
    pub is_referenced_as_parent: bool,
    /// 缺失的父 CommitId 列表（state = PendingParents 时非空）。
    pub missing_parents: Vec<String>,
}

/// DAG 分析结果。
#[derive(Debug, Clone, Default)]
pub struct GraphAnalysis {
    /// 全部节点（键为 commitId 小写）。
    pub nodes: HashMap<String, GraphNode>,
    /// 有效 Head（依赖齐备且未被任何已知 Commit 引用为父版本）。
    pub heads: Vec<CommitInfo>,
    /// 父版本未到齐的 Commit（等待同步）。
    pub pending_nodes: Vec<GraphNode>,
}

impl GraphAnalysis {
    /// 是否存在多个 Head（并行提交信号）。
    pub fn has_multiple_heads(&self) -> bool {
        self.heads.len() > 1
    }
}

/// 分析全部 Commit，计算 Head、PendingNodes 与父子引用关系。
pub fn analyze(commits: &[CommitInfo]) -> GraphAnalysis {
    let mut by_id: HashMap<String, GraphNode> = HashMap::new();
    for commit in commits {
        let key = commit.commit_id.to_ascii_lowercase();
        by_id.insert(
            key,
            GraphNode {
                commit: commit.clone(),
                state: NodeState::Complete,
                is_referenced_as_parent: false,
                missing_parents: Vec::new(),
            },
        );
    }

    let mut pending: Vec<GraphNode> = Vec::new();
    let keys: Vec<String> = by_id.keys().cloned().collect();
    for key in &keys {
        let node = by_id.get(key).expect("节点已存在");
        let missing: Vec<String> = node
            .commit
            .parent_ids
            .iter()
            .filter(|p| !by_id_contains(&by_id, p))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let node = by_id.get_mut(key).expect("节点已存在");
            node.state = NodeState::PendingParents;
            node.missing_parents = missing;
            pending.push(node.clone());
        }
    }

    for key in &keys {
        let parents = by_id
            .get(key)
            .map(|n| n.commit.parent_ids.clone())
            .unwrap_or_default();
        for parent in parents {
            let parent_key = parent.to_ascii_lowercase();
            if let Some(parent_node) = by_id.get_mut(&parent_key) {
                parent_node.is_referenced_as_parent = true;
            }
        }
    }

    let mut heads: Vec<CommitInfo> = by_id
        .values()
        .filter(|n| n.state == NodeState::Complete && !n.is_referenced_as_parent)
        .map(|n| n.commit.clone())
        .collect();
    heads.sort_by(|a, b| a.created_at_utc.cmp(&b.created_at_utc));

    pending.sort_by(|a, b| a.commit.created_at_utc.cmp(&b.commit.created_at_utc));

    GraphAnalysis {
        nodes: by_id,
        heads,
        pending_nodes: pending,
    }
}

fn by_id_contains(by_id: &HashMap<String, GraphNode>, commit_id: &str) -> bool {
    by_id.contains_key(&commit_id.to_ascii_lowercase())
}

/// 判断 candidate 是否是 ancestor_id 的后代（可达，含自身，忽略大小写）。
/// 父版本未同步到本机时不可达，按否处理；对环做 visited 防御。
pub fn is_descendant_of(
    nodes: &HashMap<String, GraphNode>,
    candidate_id: &str,
    ancestor_id: &str,
) -> bool {
    if candidate_id.eq_ignore_ascii_case(ancestor_id) {
        return true;
    }

    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(candidate_id.to_owned());

    while let Some(current) = queue.pop_front() {
        let current_key = current.to_ascii_lowercase();
        if !visited.insert(current_key.clone()) {
            continue;
        }
        if current.eq_ignore_ascii_case(ancestor_id) {
            return true;
        }
        if let Some(node) = nodes.get(&current_key) {
            for parent in &node.commit.parent_ids {
                queue.push_back(parent.clone());
            }
        }
    }

    false
}

/// 从 commit_id 到 head 的所有祖先 CommitId（含自身）。
pub fn collect_ancestors(nodes: &HashMap<String, GraphNode>, commit_id: &str) -> HashSet<String> {
    let mut result: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(commit_id.to_owned());

    while let Some(current) = queue.pop_front() {
        let current_key = current.to_ascii_lowercase();
        if !result.insert(current_key.clone()) {
            continue;
        }
        if let Some(node) = nodes.get(&current_key) {
            for parent in &node.commit.parent_ids {
                queue.push_back(parent.clone());
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(id: &str, parent_ids: &[&str], created_at: &str) -> CommitInfo {
        CommitInfo {
            commit_id: id.to_owned(),
            game_id: "game-1".to_owned(),
            device_id: "device-1".to_owned(),
            parent_ids: parent_ids.iter().map(|s| (*s).to_owned()).collect(),
            manifest_hash: "a".repeat(64),
            created_at_utc: created_at.to_owned(),
            message: None,
            ..CommitInfo::default()
        }
    }

    #[test]
    fn analyze_chain_has_single_head_and_no_pending() {
        let c1 = commit("c1", &[], "2026-01-01T00:00:01Z");
        let c2 = commit("c2", &["c1"], "2026-01-01T00:00:02Z");
        let c3 = commit("c3", &["c2"], "2026-01-01T00:00:03Z");

        let analysis = analyze(&[c1, c2, c3]);

        assert_eq!(analysis.heads.len(), 1);
        assert_eq!(analysis.heads[0].commit_id, "c3");
        assert!(!analysis.has_multiple_heads());
        assert!(analysis.pending_nodes.is_empty());
        assert!(analysis.nodes["c1"].is_referenced_as_parent);
        assert!(analysis.nodes["c2"].is_referenced_as_parent);
        assert!(!analysis.nodes["c3"].is_referenced_as_parent);
    }

    #[test]
    fn analyze_fork_produces_two_heads() {
        let c1 = commit("c1", &[], "2026-01-01T00:00:01Z");
        let c2a = commit("c2a", &["c1"], "2026-01-01T00:00:02Z");
        let c2b = commit("c2b", &["c1"], "2026-01-01T00:00:03Z");

        let analysis = analyze(&[c1, c2a, c2b]);

        assert!(analysis.has_multiple_heads());
        assert_eq!(analysis.heads.len(), 2);
        assert!(analysis.heads.iter().any(|h| h.commit_id == "c2a"));
        assert!(analysis.heads.iter().any(|h| h.commit_id == "c2b"));
        assert!(analysis.pending_nodes.is_empty());
    }

    #[test]
    fn analyze_missing_parent_goes_pending_and_not_head() {
        let c1 = commit("c1", &[], "2026-01-01T00:00:01Z");
        let c2 = commit("c2", &["missing-parent"], "2026-01-01T00:00:02Z");

        let analysis = analyze(&[c1, c2]);

        assert_eq!(analysis.pending_nodes.len(), 1);
        assert_eq!(analysis.pending_nodes[0].commit.commit_id, "c2");
        assert!(analysis.pending_nodes[0].missing_parents.iter().any(|p| p == "missing-parent"));
        assert_eq!(analysis.heads.len(), 1);
        assert_eq!(analysis.heads[0].commit_id, "c1");
        assert!(!analysis.has_multiple_heads());
    }

    #[test]
    fn analyze_partially_missing_parent_is_pending() {
        let c1 = commit("c1", &[], "2026-01-01T00:00:01Z");
        let c2 = commit("c2", &["c1", "missing-parent"], "2026-01-01T00:00:02Z");

        let analysis = analyze(&[c1, c2]);

        assert_eq!(analysis.pending_nodes.len(), 1);
        assert_eq!(analysis.pending_nodes[0].commit.commit_id, "c2");
        assert!(analysis.heads.is_empty());
    }

    #[test]
    fn is_descendant_of_chain() {
        let c1 = commit("c1", &[], "2026-01-01T00:00:01Z");
        let c2 = commit("c2", &["c1"], "2026-01-01T00:00:02Z");
        let c3 = commit("c3", &["c2"], "2026-01-01T00:00:03Z");
        let analysis = analyze(&[c1, c2, c3]);

        assert!(is_descendant_of(&analysis.nodes, "c3", "c1"));
        assert!(is_descendant_of(&analysis.nodes, "c2", "c1"));
        assert!(is_descendant_of(&analysis.nodes, "c1", "c1"));
        assert!(!is_descendant_of(&analysis.nodes, "c1", "c3"));
        assert!(!is_descendant_of(&analysis.nodes, "c1", "unknown"));
    }

    #[test]
    fn is_descendant_of_merge_reaches_both_branches() {
        let c1 = commit("c1", &[], "2026-01-01T00:00:01Z");
        let c2a = commit("c2a", &["c1"], "2026-01-01T00:00:02Z");
        let c2b = commit("c2b", &["c1"], "2026-01-01T00:00:03Z");
        let merge = commit("merge", &["c2a", "c2b"], "2026-01-01T00:00:04Z");
        let analysis = analyze(&[c1, c2a, c2b, merge]);

        assert!(is_descendant_of(&analysis.nodes, "merge", "c2a"));
        assert!(is_descendant_of(&analysis.nodes, "merge", "c2b"));
        assert!(is_descendant_of(&analysis.nodes, "merge", "c1"));
    }

    #[test]
    fn collect_ancestors_includes_all_and_self() {
        let c1 = commit("c1", &[], "2026-01-01T00:00:01Z");
        let c2 = commit("c2", &["c1"], "2026-01-01T00:00:02Z");
        let c3 = commit("c3", &["c2"], "2026-01-01T00:00:03Z");
        let analysis = analyze(&[c1, c2, c3]);

        let ancestors = collect_ancestors(&analysis.nodes, "c3");

        let expected: HashSet<String> = ["c1", "c2", "c3"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(ancestors, expected);
    }

    #[test]
    fn self_reference_and_cycle_are_defended() {
        // 自引用节点被自身引用为父，因此不是 Head；遍历不会死循环。
        let self_ref = commit("self", &["self"], "2026-01-01T00:00:01Z");
        // 环 a <-> b。
        let a = commit("a", &["b"], "2026-01-01T00:00:02Z");
        let b = commit("b", &["a"], "2026-01-01T00:00:03Z");

        let analysis = analyze(&[self_ref, a, b]);

        assert!(analysis.nodes["self"].is_referenced_as_parent);
        assert!(analysis.heads.is_empty());
        assert!(!is_descendant_of(&analysis.nodes, "a", "unreachable"));
        assert!(is_descendant_of(&analysis.nodes, "a", "b"));
        let ancestors = collect_ancestors(&analysis.nodes, "a");
        let expected: HashSet<String> = ["a", "b"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(ancestors, expected);
    }
}
