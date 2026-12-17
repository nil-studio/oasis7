// Local teaching exercise only. No live world objects, player capabilities or provider keys.
const key = "oasis7.first-iron.v1";
export const freshTrial = () => ({ route: null, built: false, charged: false, done: false, tips: 3 });

export function inventory(trial) {
  const far = trial.route === "far";
  return {
    power: 12 - (far ? 6 : trial.route ? 2 : 0) + (trial.charged ? 2 : 0) - (trial.done ? 8 : 0),
    ore: (far ? 8 : trial.route ? 4 : 0) - (trial.done ? 4 : 0),
  };
}

export function choices(trial) {
  if (trial.done) return [];
  const allowed = [];
  if (!trial.route) allowed.push("near", "far");
  if (!trial.built) allowed.push("build");
  if (inventory(trial).power < 8) allowed.push("charge");
  return allowed.length ? allowed : ["smelt"];
}

export function advanceTrial(trial, action) {
  if (!choices(trial).includes(action)) return trial;
  switch (action) {
    case "near":
    case "far": return { ...trial, route: action };
    case "build": return { ...trial, built: true };
    case "charge": return { ...trial, charged: true };
    case "smelt": return { ...trial, done: true };
  }
}

// Persist only a replayable sequence of decisions. Reject impossible or stale combinations.
export function readTrial(accountId = null) {
  try {
    const value = JSON.parse(accountId ? localStorage.getItem(key + "." + accountId) : sessionStorage.getItem(key));
    if (!value || (accountId && value.done !== true) || !Number.isInteger(value.tips) || value.tips < 0 || value.tips > 3) return null;
    let state = freshTrial();
    for (const action of [value.route, value.built && "build", value.charged && "charge", value.done && "smelt"]) {
      if (action) state = advanceTrial(state, action);
    }
    if (Object.keys(state).some(k => k !== "tips" && state[k] !== value[k])) return null;
    return { ...state, tips: value.tips };
  } catch { return null; }
}

export function storeTrial(trial, accountId = null) {
  try {
    if (accountId) localStorage.setItem(key + "." + accountId, JSON.stringify(trial));
    else sessionStorage.setItem(key, JSON.stringify(trial));
    return true;
  } catch { return false; }
}

export function clearTrial() {
  try { sessionStorage.removeItem(key); } catch { /* Memory-only play remains available. */ }
}
