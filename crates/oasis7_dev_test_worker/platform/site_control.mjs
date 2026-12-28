// Site control is synchronous inside the actor. A deployed release attestation
// pins the actual namespace-specific actor; the request cannot supply this ID.
function actor(state, env, id) {
  if (!state.id.equals(env.DEV_TEST_ACCOUNTS.idFromName('account-service-v1')) ||
      state.id.toString() !== id) throw Error('wrong actor');
}
function exists(db,name) {
  return db.exec("SELECT name FROM sqlite_master WHERE type='table' AND name=?", name).toArray().length>0;
}
function hasRecords(db) {
  return exists(db,'dev_test_records') &&
    db.exec('SELECT id FROM dev_test_records LIMIT 1').toArray().length>0;
}
function fence(db) {
  return db.exec('SELECT revision,digest,journal FROM site_control WHERE id=1').one();
}
function checked(db, revision, digest, journal, advance) {
  const row=fence(db);
  if (!/^[1-9][0-9]{0,19}$/.test(row.revision) || !/^[0-9a-f]{64}$/.test(row.digest) ||
      row.journal!==journal || BigInt(row.revision)>BigInt(revision) ||
      (row.revision===revision && row.digest!==digest) || (!advance && row.revision!==revision))
    throw Error('control history mismatch');
}

// C4 compatibility sites lack a control fence. A controlled deployment never
// falls back to those readers, even if an operator removes its binding.
export function checkControlSite(state, env, id, revision, digest, journal) {
  const db=state.storage.sql;
  if (!id) {
    if (exists(db,'site_control') || exists(db,'site_nonces')) throw Error('missing control');
    return;
  }
  actor(state, env, id);
  checked(db, revision, digest, journal, false);
  if (!exists(db,'site_nonces')) throw Error('missing history');
}

export function controlOccupied(state, env, id) {
  actor(state,env,id);
  const db=state.storage.sql;
  return exists(db,'site_control') || exists(db,'site_nonces') || hasRecords(db) ||
    (exists(db,'directory_reads') && db.exec('SELECT id FROM directory_reads LIMIT 1').toArray().length>0);
}

const columns = [['__policy_initialized','anchor'],['policy-meta','accounts'],
  ['account-site','journal'],['account-consumers','history']];

// Never initialize on a read, partial restore, or ordinary directory/MCP write.
export function commitControlSite(state, env, input) {
  const {id, revision, digest, nonce, expires, deadline, previous, next, unusedUntil}=JSON.parse(input);
  const db=state.storage.sql;
  actor(state,env,id);
  state.storage.transactionSync(()=>{
    const now=Math.floor(Date.now()/1000);
    if (deadline<=now || deadline>expires || expires>now+30) throw Error('expired');
    if (previous===null) {
      if (!next || unusedUntil<=now || controlOccupied(state,env,id)) throw Error('not blank');
      db.exec('CREATE TABLE IF NOT EXISTS dev_test_records (id TEXT PRIMARY KEY, body TEXT NOT NULL)');
      db.exec('CREATE TABLE site_control (id INTEGER PRIMARY KEY, revision TEXT NOT NULL, digest TEXT NOT NULL, journal TEXT NOT NULL)');
      db.exec('CREATE TABLE site_nonces (id TEXT PRIMARY KEY, expiry INTEGER NOT NULL)');
    } else {
      checked(db,revision,digest,JSON.parse(previous.anchor).journal,true);
      for (const [key,field] of columns) {
        const row=db.exec('SELECT body FROM dev_test_records WHERE id=?',key).one();
        if (!row.body || row.body!==previous[field]) throw Error('changed');
      }
    }
    db.exec('DELETE FROM site_nonces WHERE expiry<=?',now);
    if (db.exec('SELECT COUNT(*) AS n FROM site_nonces').one().n>=512) throw Error('busy');
    // A successful write can have a shorter service lease than its signed
    // RPC. Retain the nonce for the whole RPC lifetime, including readback.
    db.exec('INSERT INTO site_nonces VALUES(?,?)',nonce,expires);
    if (next) {
      for (const [key,field] of columns) {
        db.exec('INSERT INTO dev_test_records(id,body) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body',
          key,next[field]);
      }
    }
    const journal=JSON.parse((next??previous).anchor).journal;
    db.exec('INSERT INTO site_control VALUES(1,?,?,?) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,digest=excluded.digest,journal=excluded.journal',
      revision,digest,journal);
  });
}
