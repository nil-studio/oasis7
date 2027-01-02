// @ts-check
import { BrowserGameStorageError, openRetryableIndexedDB } from "../browser_game_identity.js";

export { BrowserGameStorageError, openRetryableIndexedDB };

export async function runTransientIndexedDBOperation(options, runWithDb) {
  const handle = openRetryableIndexedDB(options);
  try {
    const db = await handle.open();
    return await runWithDb(db);
  } finally {
    handle.close();
  }
}
