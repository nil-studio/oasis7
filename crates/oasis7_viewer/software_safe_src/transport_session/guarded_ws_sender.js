// @ts-check
import { isOpenViewerSocket } from "./epoch_action_guard.js";

export function createRawSocketJsonSender(getSocket) {
  return function sendSocketJson(payload) {
    const socket = typeof getSocket === "function" ? getSocket() : null;
    if (!socket || !isOpenViewerSocket(socket)) {
      throw new Error("viewer websocket is not connected");
    }
    socket.send(JSON.stringify(payload));
  };
}

export function sendGuardedJson(sendJson, payload, {
  onBeforeSend,
  onAfterSend,
  onRollback,
} = {}) {
  onBeforeSend?.();
  try {
    sendJson(payload);
  } catch (error) {
    onRollback?.(error);
    throw error;
  }
  onAfterSend?.();
}

export function trySendGuardedJson(sendJson, payload, {
  when = true,
  onBeforeSend,
  onAfterSend,
  onRollback,
} = {}) {
  const allowed = typeof when === "function" ? when() : Boolean(when);
  if (!allowed) return false;
  try {
    sendGuardedJson(sendJson, payload, { onBeforeSend, onAfterSend, onRollback });
    return true;
  } catch {
    return false;
  }
}

export function sendGuardedJsonWithAck(sendJson, payload, {
  ackMap,
  requestId,
  timeoutMs = 10000,
  createTimeoutResponse = () => ({ status: "error", error: { message: "request timed out" } }),
  setTimeoutImpl = (...args) => globalThis.setTimeout(...args),
  clearTimeoutImpl = (...args) => globalThis.clearTimeout(...args),
} = {}) {
  let timeoutId = null;
  const ackPromise = new Promise((resolve) => {
    timeoutId = setTimeoutImpl(() => {
      ackMap?.delete(requestId);
      resolve(createTimeoutResponse());
    }, timeoutMs);
    timeoutId?.unref?.();
    ackMap.set(requestId, (response) => {
      if (timeoutId !== null) clearTimeoutImpl(timeoutId);
      resolve(response);
    });
  });
  try {
    sendJson(payload);
  } catch (error) {
    if (timeoutId !== null) clearTimeoutImpl(timeoutId);
    ackMap?.delete(requestId);
    throw error;
  }
  return ackPromise;
}
