use super::*;

#[test]
fn runtime_gameplay_actions_enable_assembler_recipes_at_runtime_power_boundaries() {
    let _guard = lock_test_llm_env();
    struct PowerBoundaryCase<'a> {
        seed: u8,
        action_id: &'a str,
        materials: &'a [(&'a str, i64)],
        exact_power: i64,
    }
    let cases = [
        PowerBoundaryCase {
            seed: 52,
            action_id: crate::viewer::ACTION_SCHEDULE_ASSEMBLER_MOTOR_MK1,
            materials: &[("gear", 4), ("copper_wire", 6), ("hardware_part", 1)],
            exact_power: 14,
        },
        PowerBoundaryCase {
            seed: 53,
            action_id: crate::viewer::ACTION_SCHEDULE_ASSEMBLER_LOGISTICS_DRONE,
            materials: &[
                ("motor_mk1", 2),
                ("control_chip", 1),
                ("iron_ingot", 2),
                ("hardware_part", 2),
            ],
            exact_power: 12,
        },
    ];

    for case in cases {
        let (mut server, agent_id, public_key, private_key) =
            setup_runtime_industrial_gameplay_session(case.seed);
        build_first_smelter_via_gameplay_action(
            &mut server,
            agent_id.as_str(),
            public_key.as_str(),
            private_key.as_str(),
            u64::from(case.seed),
        );
        settle_one_smelter_iron_ingot_job(
            &mut server,
            agent_id.as_str(),
            public_key.as_str(),
            private_key.as_str(),
            u64::from(case.seed) + 1,
        );
        build_first_assembler_via_gameplay_action(
            &mut server,
            agent_id.as_str(),
            public_key.as_str(),
            private_key.as_str(),
            u64::from(case.seed) + 10,
        );
        seed_assembler_site_materials(&mut server, case.materials);

        server
            .world
            .set_agent_resource_balance(
                agent_id.as_str(),
                ResourceKind::Electricity,
                case.exact_power,
            )
            .expect("seed exact assembler recipe runtime power");
        let gameplay = expect_player_gameplay(&mut server, "assembler runtime power boundary");
        let action = smelter_schedule_action(&gameplay, case.action_id);
        assert_eq!(
            action.disabled_reason, None,
            "runtime-valid power must keep {} enabled",
            case.action_id
        );

        server
            .world
            .set_agent_resource_balance(
                agent_id.as_str(),
                ResourceKind::Electricity,
                case.exact_power - 1,
            )
            .expect("drain one unit below assembler recipe runtime power");
        let gameplay = expect_player_gameplay(&mut server, "assembler below power boundary");
        let action = smelter_schedule_action(&gameplay, case.action_id);
        let disabled_reason = action
            .disabled_reason
            .as_deref()
            .expect("one below runtime power must disable scheduling");
        assert!(disabled_reason.contains(&format!("need {}", case.exact_power)));
        assert!(disabled_reason.contains("replenish electricity"));
    }
}
