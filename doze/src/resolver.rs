use std::collections::{HashMap, HashSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::time;

use tracing::{debug, error, info_span};

use crate::{ArtifactTag, Graph, PrimordialLedger, RuleError};

pub struct Plan {
    // The IDs of the Rules that are planned.
    pub rules: Vec<String>,
}

impl Plan {
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }
}

impl Default for Plan {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub enum PlanningError {
    Cycle,
    SourceUnreadable(RuleError),
}

impl fmt::Display for PlanningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlanningError::Cycle => write!(f, "cycle in graph"),
            PlanningError::SourceUnreadable(e) => {
                write!(f, "could not compute source checksum: {e}")
            }
        }
    }
}

impl Error for PlanningError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PlanningError::Cycle => None,
            PlanningError::SourceUnreadable(e) => Some(e),
        }
    }
}

pub enum ResolveMode {
    /// Check all of the Artifacts to schedule corresponding Rules if they are outdated.
    Full,
    /// Only check the hinted Artifacts and re-run only the related Rules.
    Hinted(HashSet<ArtifactTag>),
    /// Only check the Artifacts that have no creator Rule.
    Terse,
}

pub trait Resolver {
    fn resolve(
        &self,
        mode: ResolveMode,
        graph: &Graph,
        ledger: &mut dyn PrimordialLedger,
    ) -> Result<Plan, PlanningError>;
}

// The TopologicalResolver does Kahn's algorithm to order the plan linearly.
pub struct TopologicalResolver {}

impl Resolver for TopologicalResolver {
    fn resolve(
        &self,
        mode: ResolveMode,
        graph: &Graph,
        ledger: &mut dyn PrimordialLedger,
    ) -> Result<Plan, PlanningError> {
        let start_time = time::Instant::now();
        let _span = info_span!("resolve").entered();
        debug!(graph_rules_nb = graph.rules.len(), "starting");

        // The plan contains the ordered list of Rules that must be executed to bring the Graph up-to-date.
        let mut plan = Plan::new();
        // The queue holds the Rules whose dependencies (if any) have already gone through it,
        // and a marker for dirtyness which indicates if the Rule must be put in the plan.
        let mut queue: VecDeque<(&str, bool)> = VecDeque::with_capacity(graph.rules.len());
        // Pending tracks, for each Rule with dependencies, the amount of dependencies that haven't
        // gone through the queue yet, and whether any of these dependencies need to run.
        let mut pending: HashMap<&str, (usize, bool)> = HashMap::with_capacity(graph.rules.len());
        // Count to keep track of the amount of Rules that were ordered and considered for planning.
        // If ordered_nb != graph.rules.len(), then we have a cycle in the Graph.
        let mut ordered_nb = 0;

        // First we cycle through the Graph to find primordial Rules, i.e Rules which have no dependencies.
        for (rule_id, rule) in graph.rules.iter() {
            let parents_nb = rule
                .input_tags
                .iter()
                .filter(|tag| graph.artifacts.get(*tag).unwrap().creator_rule().is_some())
                .count();

            if parents_nb > 0 {
                // Add to pending any non-primordial Rules. We don't know yet if they are dirty.
                pending.insert(rule_id, (parents_nb, false));
                continue;
            }

            // With a hint, a primordial Rule whose inputs didn't change reuses the checksum of the last recorded run,
            // instead of hashing its sources again.
            let reused_checksum = match &mode {
                ResolveMode::Hinted(changed)
                    if !rule.input_tags.iter().any(|tag| changed.contains(tag)) =>
                {
                    ledger.get_last_source_checksum(rule_id)
                }
                _ => None,
            };

            let (source_checksum, is_dirty) = match reused_checksum {
                Some(checksum) => (checksum, false),
                None => {
                    let checksum = rule
                        .source_checksum()
                        .map_err(PlanningError::SourceUnreadable)?;
                    let is_dirty = !ledger.was_rule_in_last_run(rule_id, &checksum)
                        || matches!(mode, ResolveMode::Full);
                    (checksum, is_dirty)
                }
            };

            ledger.record_rule(rule_id, &source_checksum);
            queue.push_back((rule_id, is_dirty));

            debug!(id = rule_id, is_dirty = is_dirty, "primordial rule");
        }

        // Every Rule is ordered and makes it into the queue. This happens regardless of the mode
        // and helps us always detect cycles. However, only dirty Rules make it into the Plan.
        while let Some((rule_id, is_dirty)) = queue.pop_front() {
            ordered_nb += 1;
            if is_dirty {
                plan.rules.push(rule_id.to_string());
            }

            for output_tag in graph.rules.get(rule_id).unwrap().output_tags.iter() {
                for consumer_rule_id in graph.artifacts.get(output_tag).unwrap().consumer_rules() {
                    let consumer_rule_id = consumer_rule_id.as_str();
                    let (parents_nb, consumer_dirty) = pending.get_mut(consumer_rule_id).unwrap();

                    *parents_nb -= 1;
                    *consumer_dirty |= is_dirty;

                    // Ready for ordering.
                    if *parents_nb == 0 {
                        queue.push_back((consumer_rule_id, *consumer_dirty));
                    }
                }
            }
        }

        if ordered_nb != graph.rules.len() {
            error!(
                ordered_nb,
                total_nb = graph.rules.len(),
                "{}",
                PlanningError::Cycle
            );
            return Err(PlanningError::Cycle);
        }

        debug!(planned_nb = plan.rules.len(), elapsed = ?start_time.elapsed(), "complete");
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    /* Tests different type of Graphs. */
    use std::path::Path;
    use tempfile::TempDir;

    use super::*;
    use crate::procedure::{Procedure, ProcedureError, ProcedureId, Registry};
    use crate::CacheError;
    use crate::Graph;

    struct NullLedger;
    impl PrimordialLedger for NullLedger {
        fn get_last_source_checksum(&self, _rule_checksum: &str) -> Option<String> {
            None
        }
        fn was_rule_in_last_run(&self, _rule_checksum: &str, _source_checksum: &str) -> bool {
            false
        }

        fn record_rule(&mut self, _rule_checksum: &str, _source_checksum: &str) {}
        fn flush(&mut self) -> Result<(), CacheError> {
            Ok(())
        }
    }

    struct NoOp;
    impl Procedure for NoOp {
        fn exec(&mut self, _rule: &mut crate::rule::Rule) -> Result<(), ProcedureError> {
            Ok(())
        }
    }

    fn registry() -> Registry {
        let mut reg = Registry::new();
        reg.register("noop".to_string(), || Box::new(NoOp));
        reg
    }

    fn add(
        graph: &mut Graph,
        input_tags: &[&str],
        output_tags: &[&str],
        registry: &Registry,
        dir: &Path,
    ) -> String {
        for input_tag in input_tags {
            let path = dir.join(input_tag);
            if !path.exists() {
                std::fs::write(dir.join(input_tag), b"placeholder").unwrap();
            }
        }

        let dir_str = dir.to_string_lossy().into_owned();
        graph
            .add_rule(
                input_tags.iter().map(|s| s.to_string()).collect(),
                output_tags.iter().map(|s| s.to_string()).collect(),
                dir_str.clone(),
                dir_str,
                ProcedureId("noop".to_string()),
                registry,
            )
            .expect("add_rule should succeed")
    }

    fn pos(plan: &Plan, checksum: &str) -> usize {
        plan.rules
            .iter()
            .position(|id| id == checksum)
            .unwrap_or_else(|| panic!("rule [{checksum}] missing from plan"))
    }

    #[test]
    fn linear() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        let a = add(&mut graph, &["first"], &["second"], &registry, dir.path());
        let b = add(&mut graph, &["second"], &["third"], &registry, dir.path());
        let c = add(&mut graph, &["third"], &["final"], &registry, dir.path());

        let plan = TopologicalResolver {}
            .resolve(ResolveMode::Full, &graph, &mut NullLedger)
            .unwrap();

        assert_eq!(plan.rules.len(), 3);
        assert!(pos(&plan, &a) < pos(&plan, &b));
        assert!(pos(&plan, &b) < pos(&plan, &c));
    }

    #[test]
    fn diamond() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        let a = add(&mut graph, &["first"], &["second"], &registry, dir.path());
        let b = add(&mut graph, &["second"], &["third"], &registry, dir.path());
        let c = add(&mut graph, &["second"], &["fourth"], &registry, dir.path());
        let d = add(
            &mut graph,
            &["third", "fourth"],
            &["final"],
            &registry,
            dir.path(),
        );

        let plan = TopologicalResolver {}
            .resolve(ResolveMode::Full, &graph, &mut NullLedger)
            .unwrap();

        assert_eq!(plan.rules.len(), 4);
        assert!(pos(&plan, &a) < pos(&plan, &b));
        assert!(pos(&plan, &a) < pos(&plan, &c));
        assert!(pos(&plan, &b) < pos(&plan, &d));
        assert!(pos(&plan, &c) < pos(&plan, &d));
    }

    #[test]
    fn disconnected() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        let a1 = add(&mut graph, &["src1"], &["out1"], &registry, dir.path());
        let a2 = add(&mut graph, &["out1"], &["out2"], &registry, dir.path());
        let b1 = add(&mut graph, &["src2"], &["out3"], &registry, dir.path());

        let plan = TopologicalResolver {}
            .resolve(ResolveMode::Full, &graph, &mut NullLedger)
            .unwrap();

        // No ordering assumed between the two chains.
        assert_eq!(plan.rules.len(), 3);
        assert!(pos(&plan, &a1) < pos(&plan, &a2));
        let _ = b1;
    }

    #[test]
    fn multiple_primordial_inputs() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        let r = add(
            &mut graph,
            &["first", "second"],
            &["final"],
            &registry,
            dir.path(),
        );

        let plan = TopologicalResolver {}
            .resolve(ResolveMode::Full, &graph, &mut NullLedger)
            .unwrap();

        assert_eq!(plan.rules.len(), 1);
        assert_eq!(plan.rules[0], r);
    }

    #[test]
    fn all_rules_present_exactly_once() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        add(&mut graph, &["first"], &["second"], &registry, dir.path());
        add(&mut graph, &["second"], &["third"], &registry, dir.path());
        add(&mut graph, &["second"], &["fourth"], &registry, dir.path());
        add(
            &mut graph,
            &["third", "fourth"],
            &["final"],
            &registry,
            dir.path(),
        );

        let plan = TopologicalResolver {}
            .resolve(ResolveMode::Full, &graph, &mut NullLedger)
            .unwrap();

        let mut seen = std::collections::HashSet::new();
        for id in &plan.rules {
            assert!(seen.insert(id.clone()), "rule {id} scheduled twice");
        }
        assert_eq!(plan.rules.len(), graph.rules.len());
    }

    #[test]
    fn cyclic() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        add(&mut graph, &["first"], &["second"], &registry, dir.path());
        add(&mut graph, &["second"], &["third"], &registry, dir.path());
        add(&mut graph, &["third"], &["first"], &registry, dir.path());

        let result = TopologicalResolver {}.resolve(ResolveMode::Full, &graph, &mut NullLedger);

        assert!(matches!(result, Err(PlanningError::Cycle)));
    }

    #[test]
    fn cyclic_terse() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        add(&mut graph, &["src"], &["first"], &registry, dir.path());
        add(
            &mut graph,
            &["first", "third"],
            &["second"],
            &registry,
            dir.path(),
        );
        add(&mut graph, &["second"], &["third"], &registry, dir.path());

        let result = TopologicalResolver {}.resolve(ResolveMode::Terse, &graph, &mut NullLedger);

        assert!(matches!(result, Err(PlanningError::Cycle)));
    }

    // Reports every Rule in `unchanged` as part of the last run.
    struct LastRunLedger {
        unchanged: Vec<String>,
    }
    impl PrimordialLedger for LastRunLedger {
        fn get_last_source_checksum(&self, _rule_checksum: &str) -> Option<String> {
            None
        }
        fn was_rule_in_last_run(&self, rule_checksum: &str, _source_checksum: &str) -> bool {
            self.unchanged.iter().any(|id| id == rule_checksum)
        }

        fn record_rule(&mut self, _rule_checksum: &str, _source_checksum: &str) {}
        fn flush(&mut self) -> Result<(), CacheError> {
            Ok(())
        }
    }

    #[test]
    fn terse_one_parent_unchanged() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        let a = add(&mut graph, &["src1"], &["first"], &registry, dir.path());
        let b = add(&mut graph, &["src2"], &["second"], &registry, dir.path());
        let c = add(
            &mut graph,
            &["first", "second"],
            &["final"],
            &registry,
            dir.path(),
        );

        let mut ledger = LastRunLedger { unchanged: vec![b] };
        let plan = TopologicalResolver {}
            .resolve(ResolveMode::Terse, &graph, &mut ledger)
            .unwrap();

        assert_eq!(plan.rules, vec![a, c]);
    }

    #[test]
    fn consumer_of_several_outputs_of_one_rule() {
        let mut graph = Graph::new();
        let registry = registry();
        let dir = TempDir::new().unwrap();

        let a = add(
            &mut graph,
            &["src"],
            &["first", "second"],
            &registry,
            dir.path(),
        );
        let b = add(
            &mut graph,
            &["first", "second"],
            &["final"],
            &registry,
            dir.path(),
        );

        let plan = TopologicalResolver {}
            .resolve(ResolveMode::Full, &graph, &mut NullLedger)
            .unwrap();

        assert_eq!(plan.rules, vec![a, b]);
    }

    mod ordering {
        /* Tests out-of-order Graphs. */

        use std::collections::HashMap;

        use rand::rngs::StdRng;
        use rand::seq::SliceRandom;
        use rand::{RngExt, SeedableRng};

        use super::*;
        use crate::graph::Graph;

        #[test]
        fn diamond_reversed() {
            let mut graph = Graph::new();
            let registry = registry();
            let dir = TempDir::new().unwrap();

            let d = add(
                &mut graph,
                &["third", "fourth"],
                &["final"],
                &registry,
                dir.path(),
            );
            let c = add(&mut graph, &["second"], &["fourth"], &registry, dir.path());
            let b = add(&mut graph, &["second"], &["third"], &registry, dir.path());
            let a = add(&mut graph, &["first"], &["second"], &registry, dir.path());

            let plan = TopologicalResolver {}
                .resolve(ResolveMode::Full, &graph, &mut NullLedger)
                .unwrap();

            assert_eq!(plan.rules.len(), 4);
            assert!(pos(&plan, &a) < pos(&plan, &b));
            assert!(pos(&plan, &a) < pos(&plan, &c));
            assert!(pos(&plan, &b) < pos(&plan, &d));
            assert!(pos(&plan, &c) < pos(&plan, &d));
        }

        #[test]
        fn diamond_random() {
            let seed: u64 = rand::rng().random();
            let mut rng = StdRng::seed_from_u64(seed);

            let mut graph = Graph::new();
            let registry = registry();
            let dir = TempDir::new().unwrap();

            let mut specs: Vec<(&[&str], &[&str])> = vec![
                (&["first"], &["second"]),
                (&["second"], &["third"]),
                (&["second"], &["fourth"]),
                (&["third", "fourth"], &["final"]),
            ];
            specs.shuffle(&mut rng);

            let mut checksums = HashMap::new();
            for (inputs, outputs) in &specs {
                let id = add(&mut graph, inputs, outputs, &registry, dir.path());
                checksums.insert(outputs[0], id);
            }

            let plan = TopologicalResolver {}
                .resolve(ResolveMode::Full, &graph, &mut NullLedger)
                .unwrap_or_else(|e| panic!("seed {seed} failed: {e}"));

            assert!(pos(&plan, &checksums["second"]) < pos(&plan, &checksums["third"]));
            assert!(pos(&plan, &checksums["second"]) < pos(&plan, &checksums["fourth"]));
            assert!(pos(&plan, &checksums["third"]) < pos(&plan, &checksums["final"]));
            assert!(pos(&plan, &checksums["fourth"]) < pos(&plan, &checksums["final"]));
        }
    }

    mod hinted {
        /* Tests the Hinted mode, where the sentinel tells which Artifacts changed. */

        use super::*;

        // Knows the source checksum each Rule had in the last run,
        // and keeps what the resolver records during this one.
        struct HintLedger {
            last_run: HashMap<String, String>,
            recorded: Vec<(String, String)>,
        }

        impl HintLedger {
            fn new(last_run: &[(&str, &str)]) -> Self {
                Self {
                    last_run: last_run
                        .iter()
                        .map(|(rule, src)| (rule.to_string(), src.to_string()))
                        .collect(),
                    recorded: Vec::new(),
                }
            }
        }

        impl PrimordialLedger for HintLedger {
            fn get_last_source_checksum(&self, rule_checksum: &str) -> Option<String> {
                self.last_run.get(rule_checksum).cloned()
            }
            fn was_rule_in_last_run(&self, rule_checksum: &str, source_checksum: &str) -> bool {
                self.last_run
                    .get(rule_checksum)
                    .is_some_and(|src| src == source_checksum)
            }
            fn record_rule(&mut self, rule_checksum: &str, source_checksum: &str) {
                self.recorded
                    .push((rule_checksum.to_string(), source_checksum.to_string()));
            }
            fn flush(&mut self) -> Result<(), CacheError> {
                Ok(())
            }
        }

        // Same tag as `add_rule` builds for an input living in `dir`.
        fn tag(dir: &Path, name: &str) -> ArtifactTag {
            ArtifactTag(dir.join(name).to_string_lossy().into_owned())
        }

        fn hint(tags: &[ArtifactTag]) -> ResolveMode {
            ResolveMode::Hinted(tags.iter().cloned().collect())
        }

        #[test]
        fn unchanged_input_is_not_hashed() {
            let mut graph = Graph::new();
            let registry = registry();
            let dir = TempDir::new().unwrap();

            let a = add(&mut graph, &["src"], &["out"], &registry, dir.path());
            // Hashing a missing file fails with SourceUnreadable: if resolve()
            // succeeds, the source was not read.
            std::fs::remove_file(dir.path().join("src")).unwrap();

            let mut ledger = HintLedger::new(&[(&a, "last")]);
            let plan = TopologicalResolver {}
                .resolve(hint(&[]), &graph, &mut ledger)
                .unwrap();

            assert!(plan.rules.is_empty());
            assert_eq!(ledger.recorded, vec![(a, "last".to_string())]);
        }

        #[test]
        fn changed_input_is_hashed() {
            let mut graph = Graph::new();
            let registry = registry();
            let dir = TempDir::new().unwrap();

            let a = add(&mut graph, &["src"], &["out"], &registry, dir.path());

            let mut ledger = HintLedger::new(&[(&a, "last")]);
            let plan = TopologicalResolver {}
                .resolve(hint(&[tag(dir.path(), "src")]), &graph, &mut ledger)
                .unwrap();

            let current = graph.rules[&a].source_checksum().unwrap();
            assert_eq!(plan.rules, vec![a.clone()]);
            assert_eq!(ledger.recorded, vec![(a, current)]);
        }

        #[test]
        fn changed_input_with_same_content_stays_clean() {
            // e.g. a file saved or touched without being edited.
            let mut graph = Graph::new();
            let registry = registry();
            let dir = TempDir::new().unwrap();

            let a = add(&mut graph, &["src"], &["out"], &registry, dir.path());
            let current = graph.rules[&a].source_checksum().unwrap();

            let mut ledger = HintLedger::new(&[(&a, &current)]);
            let plan = TopologicalResolver {}
                .resolve(hint(&[tag(dir.path(), "src")]), &graph, &mut ledger)
                .unwrap();

            assert!(plan.rules.is_empty());
        }

        #[test]
        fn rule_missing_from_ledger_is_hashed() {
            let mut graph = Graph::new();
            let registry = registry();
            let dir = TempDir::new().unwrap();

            let a = add(&mut graph, &["src"], &["out"], &registry, dir.path());

            let mut ledger = HintLedger::new(&[]);
            let plan = TopologicalResolver {}
                .resolve(hint(&[]), &graph, &mut ledger)
                .unwrap();

            let current = graph.rules[&a].source_checksum().unwrap();
            assert_eq!(plan.rules, vec![a.clone()]);
            assert_eq!(ledger.recorded, vec![(a, current)]);
        }

        #[test]
        fn changed_input_dirties_consumers_only() {
            let mut graph = Graph::new();
            let registry = registry();
            let dir = TempDir::new().unwrap();

            let a = add(&mut graph, &["src1"], &["first"], &registry, dir.path());
            let b = add(&mut graph, &["src2"], &["second"], &registry, dir.path());
            let c = add(
                &mut graph,
                &["first", "second"],
                &["final"],
                &registry,
                dir.path(),
            );

            let mut ledger = HintLedger::new(&[(&a, "last_a"), (&b, "last_b")]);
            let plan = TopologicalResolver {}
                .resolve(hint(&[tag(dir.path(), "src2")]), &graph, &mut ledger)
                .unwrap();

            assert_eq!(plan.rules, vec![b, c]);
        }
    }
}
