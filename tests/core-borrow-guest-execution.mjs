import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
const worker=fileURLToPath(new URL('./core-borrow-guest-worker.mjs',import.meta.url));
export function executeBorrowGuest(path,timeout=5000){
  assert.ok(Number.isSafeInteger(timeout)&&timeout>0&&timeout<=30000,'invalid guest timeout');
  const result=spawnSync(process.execPath,[worker,path],{encoding:'utf8',timeout,killSignal:'SIGKILL',maxBuffer:65536,windowsHide:true});
  if(result.error)throw result.error;
  assert.equal(result.signal,null,'guest killed');
  assert.equal(result.status,0,'guest subprocess failed: '+result.stderr.slice(0,4096));
  assert.equal(result.stderr,'','unexpected guest stderr');
  assert.equal(result.stdout,'CORE_BORROW_GUEST_EXIT_42\n','missing or malformed execution receipt');
}
