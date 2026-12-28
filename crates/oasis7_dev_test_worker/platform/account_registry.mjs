// The actor owns one fixed registry, never a table selected by an HTTP input.
function check(state,env,revision,digest) {
  const actor=env.DEV_TEST_ACCOUNTS.idFromName('account-gateway-v1');
  if (!state.id.equals(actor)) throw Error('wrong actor');
  const db=state.storage.sql;
  const row=db.exec('SELECT revision,digest FROM directory_fence WHERE id=1').one();
  if (row.revision!==revision || row.digest!==digest) throw Error('deployment changed');
  return db;
}
function present(db) {
  const journal=db.exec("SELECT name FROM sqlite_master WHERE type='table' AND name='account_registry'").toArray().length;
  const anchor=db.exec('PRAGMA table_info(directory_fence)').toArray().some(c=>c.name==='registry_head');
  if (!!journal!==anchor) throw Error('partial registry');
  return anchor;
}
function read(db) {
  const {registry_head:head}=db.exec('SELECT registry_head FROM directory_fence WHERE id=1').one();
  const {image}=db.exec('SELECT image FROM account_registry WHERE id=1').one();
  if (!/^[0-9a-f]{64}$/.test(head) || !image) throw Error('registry unavailable');
  return head+'\n'+image;
}
export function readRegistry(state,env,revision,digest,enabled) {
  const db=check(state,env,revision,digest);
  if (!present(db)) return '';
  if (!enabled) throw Error('registry required');
  return read(db);
}

// Only an explicit, short-lived, deployment-owned provisioning attestation
// can authorize the first transaction. Never repair an existing table.
export function saveRegistry(state,env,revision,digest,previous,head,image,lease) {
  state.storage.transactionSync(()=>{
    const db=check(state,env,revision,digest);
    if (!previous) {
      const now=Math.floor(Date.now()/1000);
      if (present(db) || !lease || lease.length>1024) throw Error('not blank');
      const proof=JSON.parse(lease);
      if (proof.actor_id!==state.id.toString() || proof.revision!==revision ||
          !Number.isSafeInteger(proof.unused_until) || proof.unused_until<=now ||
          proof.unused_until>now+900) throw Error('invalid provision');
      db.exec('ALTER TABLE directory_fence ADD COLUMN registry_head TEXT');
      db.exec('CREATE TABLE account_registry(id INTEGER PRIMARY KEY, image TEXT NOT NULL)');
      db.exec('INSERT INTO account_registry VALUES(1,?)',image);
    } else {
      if (!present(db) || read(db)!==previous) throw Error('registry changed');
      db.exec('UPDATE account_registry SET image=? WHERE id=1',image);
    }
    db.exec('UPDATE directory_fence SET registry_head=? WHERE id=1',head);
  });
}

export function checkControlBinding(env,binding,opening) {
  const service=env[binding+'_CONTROL'];
  if (!service || typeof service.control!=='function') throw Error('missing control');
  if (opening && typeof env[binding]?.readDirectory!=='function') throw Error('missing directory');
}

// Each call is one attempt. A timeout is ambiguous. Only a separately signed
// lookup can recover the original result; never have the transport retry.
export async function siteControl(env,binding,wire) {
  let timer;
  try {
    const service=env[binding+'_CONTROL'];
    const timeout=new Promise((_,reject)=>{
      timer=setTimeout(()=>reject(Error('unavailable')),5000);
    });
    const reply=await Promise.race([service.control(wire),timeout]);
    if (typeof reply!=='string'||reply.length>32768)throw Error('unavailable');
    return reply;
  } finally {clearTimeout(timer);}
}
