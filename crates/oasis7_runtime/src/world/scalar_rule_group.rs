//! Shared declaration for single-node, single-output RulePlan groups.
//! Business adapters supply column meanings and identities. Activation supplies
//! instance, artifact and budget fields. Neither source grants stage authority.

use oasis7_wasm_abi::rule_plan::{
    RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleHashV1, RuleInputRefV1, RuleNodeV1,
    RulePlanLimitsV1, RulePlanV1, RuleSinkV1,
};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy)]
pub(in crate::world) struct ScalarRule {
    pub group_id: &'static str,
    pub module_id: &'static str,
    pub node_id: &'static str,
    pub interface_version: &'static str,
    pub descriptor_version: &'static str,
    pub columns: usize,
    pub source_id: &'static str,
    pub source_layout: &'static str,
    pub schema_id: &'static str,
    pub node_layout: &'static str,
    pub sink_id: &'static str,
    pub sink_layout: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScalarNodeConfig {
    pub system_id: String,
    pub instance_id: String,
    pub module_version: String,
    pub module_manifest_hash: RuleHashV1,
    pub wasm_hash: RuleHashV1,
    pub metering_schedule_hash: RuleHashV1,
    pub max_rows: u64,
    pub batch_limits: RuleBatchLimitsV1,
    pub plan_limits: RulePlanLimitsV1,
}

impl ScalarRule {
    fn descriptor(&self, id: &str, layout: &str) -> RuleDescriptorRefV1 {
        let mut hasher = Sha256::new();
        hasher.update(b"oasis7/rule-descriptor/v1\0");
        hasher.update(layout.as_bytes());
        hasher.update(b"\0");
        hasher.update(id.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.descriptor_version.as_bytes());
        RuleDescriptorRefV1 {
            id: id.to_owned(),
            version: self.descriptor_version.to_owned(),
            hash: hasher.finalize().into(),
        }
    }

    pub fn source(&self) -> RuleDescriptorRefV1 {
        self.descriptor(self.source_id, self.source_layout)
    }

    pub fn schema(&self) -> RuleDescriptorRefV1 {
        self.descriptor(self.schema_id, self.node_layout)
    }

    pub fn sink(&self) -> RuleDescriptorRefV1 {
        self.descriptor(self.sink_id, self.sink_layout)
    }

    pub fn inputs(&self) -> impl Iterator<Item = RuleInputRefV1> {
        (0..self.columns as u64).map(RuleInputRefV1::Source)
    }

    pub const OUTPUT: RuleInputRefV1 = RuleInputRefV1::EarlierNode { node: 0, column: 0 };

    fn assemble(&self, cfg: ScalarNodeConfig) -> (RuleGroupV1, RulePlanLimitsV1) {
        let group = RuleGroupV1 {
            group_id: self.group_id.to_owned(),
            source: self.source(),
            max_rows: cfg.max_rows,
            nodes: vec![RuleNodeV1 {
                node_id: self.node_id.to_owned(),
                system_id: cfg.system_id,
                instance_id: cfg.instance_id,
                module_id: self.module_id.to_owned(),
                module_version: cfg.module_version,
                module_manifest_hash: cfg.module_manifest_hash,
                wasm_hash: cfg.wasm_hash,
                interface_version: self.interface_version.to_owned(),
                metering_schedule_hash: cfg.metering_schedule_hash,
                schema: self.schema(),
                inputs: self.inputs().collect(),
                batch_limits: cfg.batch_limits,
            }],
            sinks: vec![RuleSinkV1 {
                adapter: self.sink(),
                inputs: vec![Self::OUTPUT],
            }],
        };
        (group, cfg.plan_limits)
    }

    pub fn group(&self, cfg: &ScalarNodeConfig) -> RuleGroupV1 {
        self.assemble(cfg.clone()).0
    }

    pub fn plan(&self, cfg: ScalarNodeConfig) -> RulePlanV1 {
        let (group, limits) = self.assemble(cfg);
        RulePlanV1 {
            limits,
            groups: vec![group],
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/scalar_rule_group_tests.rs"]
mod tests;
