// @ts-check
export function isOpenViewerSocket(socket) {
  const openState = globalThis.WebSocket?.OPEN ?? 1;
  return Boolean(socket && socket.readyState === openState);
}

export function isSameLiveSocket(initialSocket, latestSocket) {
  if (!isOpenViewerSocket(initialSocket) || !isOpenViewerSocket(latestSocket)) {
    return false;
  }
  return typeof initialSocket.addEventListener === "function"
    ? latestSocket === initialSocket
    : true;
}

export function captureEpochGuardSnapshot({
  getGeneration = () => 0,
  getSocket = () => null,
  state = null,
} = {}) {
  const snapshot = Object.freeze({
    generation: getGeneration(),
    socket: getSocket(),
    playerId: state?.auth?.playerId ?? null,
    publicKey: state?.auth?.publicKey ?? null,
    boundAgentId: String(state?.auth?.boundAgentId || "").trim() || null,
    wsUrl: state?.wsUrl ?? null,
    worldId: state?.worldFeed?.worldId ?? state?.worldId ?? null,
  });

  function isGenerationCurrent() {
    return getGeneration() === snapshot.generation;
  }

  function isSocketCurrent() {
    return isSameLiveSocket(snapshot.socket, getSocket());
  }

  function isSignerCurrent(
    expectedPlayerId = snapshot.playerId,
    expectedPublicKey = snapshot.publicKey,
  ) {
    return Boolean(
      state?.auth?.available
      && state.auth.playerId === expectedPlayerId
      && state.auth.publicKey === expectedPublicKey,
    );
  }

  function isCurrent({ requireSocket = true, requireSigner = false } = {}) {
    if (!isGenerationCurrent()) return false;
    if (requireSocket && !isSocketCurrent()) return false;
    if (requireSigner && !isSignerCurrent()) return false;
    return true;
  }

  return Object.freeze({
    snapshot,
    isGenerationCurrent,
    isSocketCurrent,
    isSignerCurrent,
    isCurrent,
  });
}

export async function runWithTransientBusyLock(
  {
    isBusy,
    setBusy,
    createBusyError = () => new Error("Operation is already in flight"),
    onAfterChange,
  },
  operation,
) {
  if (isBusy()) throw createBusyError();
  setBusy(true);
  onAfterChange?.();
  try {
    return await operation();
  } finally {
    setBusy(false);
    onAfterChange?.();
  }
}
