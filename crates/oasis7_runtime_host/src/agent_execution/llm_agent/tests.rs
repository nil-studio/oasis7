use super::*;
use crate::agent::LlmChatRole;
use crate::simulator_archive::archive::WorldEvent;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_resource::ResourceStock;
use oasis7_simulator::GeoPos;
use oasis7_simulator::{
    Action, Observation, ObservedAgent, ObservedLocation, PowerOrderSide, RejectReason,
    ResourceOwner, SocialAdjudicationDecision, SocialStake, WorldEventKind,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "tests_conversation_flow.rs"]
mod conversation_flow;
#[path = "tests_default_owner.rs"]
mod default_owner;
#[path = "tests_edge_cases.rs"]
mod edge_cases;
#[path = "tests_phase4_escort.rs"]
mod phase4_escort;
#[path = "tests_tool_execution.rs"]
mod tool_execution;

use conversation_flow::*;
