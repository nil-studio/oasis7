export const SHARED_GAMEPLAY_I18N_CATALOG = {
  "schemaVersion": 1,
  "goalsById": {
    "first_session_loop.configure_llm_access": {
      "title": [
        "执行玩法前请先配置模型访问",
        "Configure LLM access before gameplay execution"
      ],
      "objective": [
        "当前世界需要激活可用的模型提供方后，才能执行玩法控制。",
        "This world requires an active LLM provider before gameplay controls are allowed."
      ]
    },
    "first_session_loop.recover_runtime_sync": {
      "title": [
        "恢复已确认运行时同步",
        "Recover committed runtime sync"
      ],
      "objective": [
        "重试首轮世界反馈循环前，请先恢复已确认的运行时数据流。",
        "Repair the committed runtime feed before retrying the first world-feedback loop."
      ]
    },
    "first_session_loop.create_first_world_feedback": {
      "title": [
        "创造第一条可见世界反馈",
        "Create the first visible world feedback"
      ],
      "objective": [
        "推进世界一步，确认你的操作产生了可见的状态或事件变化。",
        "Advance the world once and confirm that your action produces a visible state or event delta."
      ]
    },
    "post_onboarding.recover_capability": {
      "title": [
        "恢复可持续能力",
        "Recover sustainable capability"
      ],
      "objective": [
        "优先恢复受阻产线或能力链，而不是重复一次性操作。",
        "Recover the blocked line or capability chain instead of repeating one-off actions."
      ]
    },
    "post_onboarding.stabilize_first_line_after_output": {
      "title": [
        "将首次产出巩固为韧性产线",
        "Harden your first output into resilient production"
      ],
      "objective": [
        "仅有一次可见产出还不够；保持首条产线持续运转，直到能从中断中恢复为可重复能力。",
        "One visible output is not enough. Keep the first line alive until it survives interruption and resumes as a repeatable capability."
      ]
    },
    "post_onboarding.choose_first_expansion_tradeoff": {
      "title": [
        "选择首次扩张取舍",
        "Choose the first expansion tradeoff"
      ],
      "objective": [
        "首条产线已足够稳定；决定下一笔投入优先换取更高产能、更强原料韧性，还是更广物流覆盖。",
        "The first line is stable enough to grow. Pick whether the next investment should buy more throughput, stronger resilience, or wider logistics reach."
      ]
    },
    "post_onboarding.choose_midloop_path": {
      "title": [
        "选择中期专业化路线",
        "Choose your mid-loop path"
      ],
      "objective": [
        "第一项可持续工业能力已上线；将其扩展为稳定的区域组织协同势能。",
        "Your first sustainable industrial capability is online. Expand it into stable organizational momentum."
      ]
    },
    "post_onboarding.stabilize_first_line": {
      "title": [
        "稳定第一条生产线",
        "Stabilize your first line"
      ],
      "objective": [
        "保持第一条生产线持续运转，直到稳定产出或暴露明确的受阻原因。",
        "Keep the first production line moving until it yields stable output or exposes a clear blocker."
      ]
    },
    "post_onboarding.start_factory_run": {
      "title": [
        "启动首次工厂生产",
        "Start your first factory run"
      ],
      "objective": [
        "将已建成的工厂投入运转，转化为可重复的工业能力。",
        "Turn the factory you built into a running, repeatable capability."
      ]
    },
    "post_onboarding.turn_material_flow_into_output": {
      "title": [
        "将物料流转化为实际产出",
        "Turn material flow into output"
      ],
      "objective": [
        "不要停留在单次采集；把资源流推进为可见的工业产出。",
        "Do not stop at one-off harvesting; push the resource flow into visible output."
      ]
    },
    "post_onboarding.establish_first_capability": {
      "title": [
        "建立第一项可持续工业能力",
        "Establish your first sustainable capability"
      ],
      "objective": [
        "首局引导循环已完成；建立第一项可持续工业成果，而非重复新手引导。",
        "The first-session action loop is complete. Create your first sustainable industrial result instead of repeating the tutorial."
      ]
    }
  },
  "goalKindAliases": {
    "createfirstworldfeedback": "first_session_loop.create_first_world_feedback",
    "establishfirstcapability": "post_onboarding.establish_first_capability",
    "turnmaterialflowintooutput": "post_onboarding.turn_material_flow_into_output",
    "startfactoryrun": "post_onboarding.start_factory_run",
    "stabilizefirstline": "post_onboarding.stabilize_first_line",
    "recovercapability": "post_onboarding.recover_capability",
    "choosefirstexpansiontradeoff": "post_onboarding.choose_first_expansion_tradeoff",
    "choosemidlooppath": "post_onboarding.choose_midloop_path"
  },
  "bridgeSubGoalIds": [
    "first_session_loop.configure_llm_access",
    "first_session_loop.recover_runtime_sync",
    "post_onboarding.stabilize_first_line_after_output"
  ],
  "bridgeGoalsByKind": {
    "recovercapability": {
      "title": [
        "恢复可持续能力",
        "Recover sustainable capability"
      ],
      "objective": [
        "先恢复阻塞点，再确认生产线重新具备可经营能力。",
        "Recover the blocker first, then confirm the line is operable again."
      ]
    },
    "stabilizefirstline": {
      "title": [
        "稳定第一条生产线",
        "Stabilize the first production line"
      ],
      "objective": [
        "先稳定第一条产线，再决定扩张、恢复或分工。",
        "Stabilize the first line before choosing expansion, recovery, or specialization."
      ]
    },
    "choosefirstexpansiontradeoff": {
      "title": [
        "选择下一条扩张路径",
        "Choose the next expansion path"
      ],
      "objective": [
        "比较下一步带来的用途、弹性和分支价值，再推进。",
        "Compare the next move's use, resilience, and branch value before advancing."
      ]
    },
    "choosemidlooppath": {
      "title": [
        "选择下一条扩张路径",
        "Choose the next expansion path"
      ],
      "objective": [
        "比较下一步带来的用途、弹性和分支价值，再推进。",
        "Compare the next move's use, resilience, and branch value before advancing."
      ]
    },
    "createfirstworldfeedback": {
      "title": [
        "确认第一条世界反馈",
        "Confirm the first world feedback"
      ],
      "objective": [
        "先拿到一条明确世界反馈，再继续后续工业选择。",
        "Get one clear world feedback signal before continuing industrial choices."
      ]
    }
  },
  "bridgeDefaultGoal": {
    "title": [
      "进入世界，建立第一条能力链",
      "Enter the world and build the first capability chain"
    ],
    "objective": [
      "先让 Agent、路线和资源关系变得可读，再推进下一步。",
      "Read the agent, route, and resource relationship before pushing the next move."
    ]
  },
  "blockerLabels": {
    "runtime_snapshot_empty_entities": [
      "认领第一个 Agent",
      "Claim the first Agent"
    ],
    "material_shortage": [
      "物料不足",
      "Missing Material"
    ],
    "power_shortage": [
      "供电不足",
      "Power Shortage"
    ],
    "governance_gate": [
      "治理门槛",
      "Governance Gate"
    ],
    "llm_required": [
      "需要 LLM",
      "LLM Required"
    ],
    "starter_oc_required": [
      "需领取启动 OC",
      "Starter OC Required"
    ],
    "runtime_sync_unavailable": [
      "运行时同步不可用",
      "Runtime Sync Unavailable"
    ],
    "execution_world_not_ready": [
      "执行世界未就绪",
      "Execution World Not Ready"
    ],
    "no_progress": [
      "没有前进",
      "No Forward Progress"
    ],
    "industrial_termination": [
      "工业作业已终止",
      "Industrial job terminated"
    ],
    "industrial_terminal": [
      "工业产出终端受阻",
      "Industrial output terminal blocked"
    ],
    "product_validation": [
      "产品验证失败",
      "Product validation failed"
    ],
    "product_validation_rejected": [
      "产品验证失败",
      "Product validation failed"
    ]
  },
  "causalityLabels": {
    "outcome_unconfirmed": [
      "等待权威结果",
      "Awaiting Authoritative Result"
    ],
    "queued_for_execution": [
      "等待执行",
      "Queued for Execution"
    ],
    "world_constraint": [
      "世界约束",
      "World Constraint"
    ],
    "agent_override": [
      "Agent 改走了别的允许路径",
      "Agent Chose Differently"
    ],
    "goal_progressed": [
      "世界已推进",
      "World Progressed"
    ],
    "request_rejected": [
      "请求被拒绝",
      "Request Rejected"
    ]
  },
  "actionLabelsById": {
    "request_snapshot": [
      "刷新玩法快照",
      "Refresh gameplay snapshot"
    ],
    "advance_step": [
      "推进 1 步",
      "Advance 1 step"
    ],
    "resume_play": [
      "恢复实时推进",
      "Resume live play"
    ],
    "pause_play": [
      "暂停实时推进",
      "Pause live play"
    ],
    "chat_first_agent": [
      "向首个可用 Agent 发送对话或指令",
      "Send one chat/command to the first available agent"
    ],
    "reprioritize": [
      "调整该 Agent 的短期目标",
      "Replace this Agent's short-term goal"
    ],
    "claim_agent": [
      "认领 Agent",
      "Claim Agent"
    ],
    "claim_first_agent": [
      "认领第一个 Agent",
      "Claim first Agent"
    ],
    "claim_starter_oc": [
      "领取初始 OC",
      "Claim starter OC"
    ],
    "release_agent_claim": [
      "释放 Agent 认领控制权",
      "Release Agent claim"
    ],
    "build_factory_smelter_mk1": [
      "排队建造一型冶炼炉",
      "Queue Smelter MK1 construction"
    ],
    "build_factory_assembler_mk1": [
      "排队建造一型装配机",
      "Queue Assembler MK1 construction"
    ],
    "build_factory_miner_mk1": [
      "排队建造一型采矿机",
      "Queue Miner MK1 construction"
    ],
    "build_factory_radiation_power_mk1": [
      "排队建造一型辐射电站",
      "Queue Radiation Power Plant MK1 construction"
    ],
    "build_factory_thermal_power_mk1": [
      "排队建造一型碳热电站",
      "Queue Carbon Thermal Power Plant MK1 construction"
    ],
    "schedule_recipe_smelter_iron_ingot": [
      "排产铁锭冶炼批次",
      "Queue iron ingot run"
    ],
    "schedule_recipe_smelter_copper_wire": [
      "排产铜线冶炼批次",
      "Queue copper wire run"
    ],
    "schedule_recipe_smelter_polymer_resin": [
      "排产聚合物树脂冶炼批次",
      "Queue polymer resin run"
    ],
    "schedule_recipe_smelter_alloy_plate": [
      "排产合金板冶炼批次",
      "Queue alloy plate run"
    ],
    "schedule_recipe_assembler_gear": [
      "排产齿轮装配批次",
      "Queue gear run"
    ],
    "schedule_recipe_assembler_control_chip": [
      "排产控制芯片装配批次",
      "Queue control chip run"
    ],
    "schedule_recipe_assembler_motor_mk1": [
      "排产一型电机装配批次",
      "Queue motor MK1 run"
    ],
    "schedule_recipe_assembler_logistics_drone": [
      "排产物流无人机装配批次",
      "Queue logistics drone run"
    ],
    "schedule_recipe_assembler_sensor_pack": [
      "排产传感器组件装配批次",
      "Queue sensor pack run"
    ],
    "schedule_recipe_assembler_module_rack": [
      "排产模块机架装配批次",
      "Queue module rack run"
    ],
    "schedule_recipe_assembler_factory_core": [
      "排产工厂核心装配批次",
      "Queue factory core run"
    ],
    "schedule_miner_extract_iron_ore": [
      "排产一型采矿机开采铁矿石",
      "Queue Miner MK1 iron ore extraction"
    ],
    "schedule_miner_extract_copper_ore": [
      "排产一型采矿机开采铜矿石",
      "Queue Miner MK1 copper ore extraction"
    ],
    "schedule_miner_extract_carbon_fuel": [
      "排产一型采矿机开采碳燃料",
      "Queue Miner MK1 carbon fuel extraction"
    ],
    "schedule_recipe_miner_extract_iron_ore": [
      "排产一型采矿机开采铁矿石",
      "Queue Miner MK1 iron ore extraction"
    ],
    "schedule_recipe_miner_extract_copper_ore": [
      "排产一型采矿机开采铜矿石",
      "Queue Miner MK1 copper ore extraction"
    ],
    "schedule_recipe_miner_extract_carbon_fuel": [
      "排产一型采矿机开采碳燃料",
      "Queue Miner MK1 carbon fuel extraction"
    ],
    "schedule_recipe_miner_extract_silicate_ore": [
      "排产一型采矿机开采硅矿石",
      "Queue Miner MK1 silicate ore extraction"
    ],
    "schedule_recipe_smelter_structural_frame": [
      "排产结构框架冶炼批次",
      "Queue structural frame run"
    ],
    "schedule_recipe_smelter_refractory_brick": [
      "排产耐火砖冶炼批次",
      "Queue refractory brick run"
    ],
    "schedule_recipe_smelter_heat_coil": [
      "排产加热线圈冶炼批次",
      "Queue heat coil run"
    ],
    "schedule_recipe_smelter_reclaim_slag": [
      "排产矿渣回炉提铁批次",
      "Queue slag reclamation run"
    ],
    "schedule_recipe_smelter_reclaim_waste_resin": [
      "排产废树脂再生批次",
      "Queue waste resin reclamation run"
    ],
    "schedule_recipe_smelter_reclaim_assembly_scrap": [
      "排产装配废料回炉批次",
      "Queue assembly scrap reclamation run"
    ],
    "schedule_recipe_smelter_reclaim_calibration_scrap": [
      "排产校准废料提铜批次",
      "Queue calibration scrap reclamation run"
    ],
    "schedule_recipe_smelter_reclaim_precision_scrap": [
      "排产精密废料提铜批次",
      "Queue precision scrap reclamation run"
    ],
    "schedule_recipe_smelter_reclaim_structural_waste": [
      "排产结构废料再生合金板批次",
      "Queue structural waste reclamation run"
    ],
    "schedule_recipe_assembler_hardware_part": [
      "排产五金标准件装配批次",
      "Queue hardware part run"
    ]
  },
  "bridgeActionOverridesByToken": {
    "claimstarteroc": [
      "领取第一笔启动 OC",
      "Claim starter OC"
    ],
    "advancestep": [
      "推进世界一步",
      "Advance 1 step"
    ],
    "livecontrolstep": [
      "推进世界一步",
      "Advance 1 step"
    ],
    "requestsnapshot": [
      "刷新世界快照",
      "Refresh world snapshot"
    ],
    "resumeplay": [
      "继续运行世界",
      "Resume live play"
    ],
    "livecontrolplay": [
      "继续运行世界",
      "Resume live play"
    ],
    "pauseplay": [
      "暂停世界运行",
      "Pause live play"
    ],
    "livecontrolpause": [
      "暂停世界运行",
      "Pause live play"
    ],
    "chatfirstagent": [
      "向选中 Agent 发送消息",
      "Message the selected agent"
    ],
    "agentchat": [
      "向选中 Agent 发送消息",
      "Message the selected agent"
    ],
    "promptcontrolapply": [
      "调整该 Agent 的短期目标",
      "Replace this Agent's short-term goal"
    ]
  }
};
