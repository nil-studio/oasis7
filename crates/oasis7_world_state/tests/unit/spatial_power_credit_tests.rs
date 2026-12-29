use super::{
    MaterialLedgerId, PowerPlantFuelDebitV1, PowerPlantTickCreditV1,
    PowerPlantTickSettlementOutcome as Outcome,
};

fn provisional() -> PowerPlantTickCreditV1 {
    PowerPlantTickCreditV1 {
        factory_id: "f".into(),
        owner_agent_id: "owner".into(),
        electricity_before: 0,
        electricity_credited: 12,
        electricity_after: 12,
        fuel_debit: Some(PowerPlantFuelDebitV1 {
            ledger: MaterialLedgerId::site("fuel"),
            material_kind: "coal".into(),
            amount: 1,
            balance_before: 3,
            balance_after: 2,
        }),
    }
}

#[test]
fn attenuation_precedes_the_final_balance_check_and_preserves_fuel() {
    for (before, output, after) in [(i64::MAX - 3, 3, i64::MAX), (50, 0, 50), (7, 12, 19)] {
        let credit = provisional();
        let expected = PowerPlantTickCreditV1 {
            electricity_before: before,
            electricity_credited: output,
            electricity_after: after,
            ..credit.clone()
        };
        assert_eq!(
            credit.settle_spatial_output(before, output),
            Outcome::Credited(expected)
        );
    }
}

#[test]
fn rejected_final_credit_has_no_fuel_debit_and_reports_the_attempted_output() {
    for (before, output) in [(i64::MAX - 3, 4), (10, -1), (-5, 4)] {
        assert_eq!(
            provisional().settle_spatial_output(before, output),
            Outcome::StalledElectricityOverflow {
                owner_agent_id: "owner".into(),
                electricity_before: before,
                attempted_credit: output,
            }
        );
    }
}
