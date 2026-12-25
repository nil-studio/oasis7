import { describe, expect, it } from "vitest";
import {
  MAIN_TOKEN_OC_DECIMALS,
  claimMoney,
  claimOwnedDetail,
  claimQuoteRows,
  formatOcAtomic,
  parseOcAtomicBigInt,
} from "./viewer_claim_formatters.js";

describe("viewer_claim_formatters decimals=9 BigInt support", () => {
  it("formats decimals=9 atomic strings and BigInts without float64 truncation", () => {
    expect(MAIN_TOKEN_OC_DECIMALS).toBe(9);
    expect(formatOcAtomic("0")).toBe("0 OC");
    expect(formatOcAtomic("100000000")).toBe("0.1 OC");
    expect(formatOcAtomic("325000000000")).toBe("325 OC");
    expect(formatOcAtomic("488000000000")).toBe("488 OC");
    expect(formatOcAtomic("10000000000000000000")).toBe("10000000000 OC");
    expect(formatOcAtomic("10000000000000000123")).toBe("10000000000.000000123 OC");
    expect(formatOcAtomic("340282366920938463463374607431768211455")).toBe(
      "340282366920938463463374607431.768211455 OC",
    );
    expect(parseOcAtomicBigInt("10000000000000000123")).not.toBe(
      parseOcAtomicBigInt("10000000000000000000"),
    );
  });

  it("renders claimQuoteRows and claimOwnedDetail with decimals=9 DecimalU128 wire strings", () => {
    const rows = Object.fromEntries(
      claimQuoteRows({
        slot_index: 1,
        owned_claim_count: 0,
        claim_cap: 1,
        total_upfront_amount: "325000000000",
        activation_fee_amount: "100000000000",
        claim_bond_amount: "200000000000",
        upkeep_per_epoch: "25000000000",
        eligible_claim_balance: "325100000000",
        transferable_liquid_balance: "100000000",
        restricted_starter_claim_balance: "0",
        auto_restricted_starter_claim_amount: "325000000000",
      }),
    );
    expect(rows["Total upfront"]).toBe("325 OC");
    expect(rows["Activation fee"]).toBe("100 OC");
    expect(rows["Bond"]).toBe("200 OC");
    expect(rows["Upkeep / epoch"]).toBe("25 OC");
    expect(rows["Eligible balance"]).toBe("325.1 OC");
    expect(rows["Liquid balance"]).toBe("0.1 OC");
    expect(rows["Restricted starter"]).toBe("0 OC");
    expect(rows["Auto starter"]).toBe("325 OC");

    expect(
      claimOwnedDetail({
        claim_bond_locked_restricted_amount: "125000000000",
        claim_bond_locked_liquid_amount: "75000000000",
        upfront_restricted_spent_amount: "225000000000",
        upfront_liquid_spent_amount: "100000000000",
      }),
    ).toBe("bond restricted=125 OC liquid=75 OC · upfront restricted=225 OC liquid=100 OC");

    expect(claimMoney({ amount: "100000000", decimals: 9, symbol: "OC" })).toBe("0.1 OC");
  });
});
