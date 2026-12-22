#[path = "oasis7_llm_agent_demo/oasis7_llm_agent_demo_cli.rs"]
mod cli;
#[path = "oasis7_llm_agent_demo/oasis7_llm_agent_demo_runtime.rs"]
mod runtime;

fn main() {
    runtime::run();
}
