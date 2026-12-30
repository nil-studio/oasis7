export function createPasskeyPromptGuard({
  credentials,
  browserPasskeyOptions,
  passkeyPromptTimeoutMs,
} = {}) {
  let activePasskeyPrompt = null;
  const promptStateListeners = new Set();

  function notifyPasskeyPromptState(active) {
    for (const listener of promptStateListeners) {
      try {
        listener(active);
      } catch {
        // Ignore UI listener errors so ceremony cleanup always completes.
      }
    }
  }

  function onPasskeyPromptStateChange(listener) {
    if (typeof listener !== "function") return () => {};
    promptStateListeners.add(listener);
    return () => {
      promptStateListeners.delete(listener);
    };
  }

  function cancelActivePasskeyPrompt(reasonCode = "passkey_cancelled") {
    if (!activePasskeyPrompt) return false;
    const current = activePasskeyPrompt;
    activePasskeyPrompt = null;
    try {
      current.controller?.abort();
    } catch {
      // Ignore AbortController teardown errors.
    }
    current.reject(
      Object.assign(new Error(reasonCode), {
        name: "NotAllowedError",
        code: reasonCode,
      }),
    );
    return true;
  }

  async function awaitPasskeyCredential(kind, rawOptions) {
    if (!credentials?.[kind]) throw new Error("passkey_unsupported");
    const parsedOptions = browserPasskeyOptions(rawOptions);
    const configuredTimeout = Number(passkeyPromptTimeoutMs);
    const optionsTimeout = Number(parsedOptions?.publicKey?.timeout);
    const timeoutMs = Number.isFinite(configuredTimeout) && configuredTimeout > 0
      ? configuredTimeout
      : (Number.isFinite(optionsTimeout) && optionsTimeout > 0 ? Math.min(optionsTimeout, 45_000) : 30_000);
    const controller = typeof AbortController === "function" ? new AbortController() : null;
    if (controller && !parsedOptions.signal) {
      parsedOptions.signal = controller.signal;
    }
    let timer = null;
    let promptEntry = null;
    notifyPasskeyPromptState(true);
    try {
      return await new Promise((resolve, reject) => {
        promptEntry = { controller, reject };
        activePasskeyPrompt = promptEntry;
        timer = setTimeout(() => {
          if (activePasskeyPrompt === promptEntry) {
            cancelActivePasskeyPrompt("NotAllowedError");
          }
        }, timeoutMs);
        timer?.unref?.();
        Promise.resolve()
          .then(() => credentials[kind](parsedOptions))
          .then(resolve, reject);
      });
    } finally {
      if (timer !== null) clearTimeout(timer);
      if (activePasskeyPrompt === promptEntry) activePasskeyPrompt = null;
      notifyPasskeyPromptState(false);
    }
  }

  return {
    awaitPasskeyCredential,
    cancelActivePasskeyPrompt,
    onPasskeyPromptStateChange,
  };
}
