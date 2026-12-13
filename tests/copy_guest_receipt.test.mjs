import test from 'node:test';
import assert from 'node:assert/strict';
import {validRejection} from './copy_guest_receipt.mjs';
const input='/tmp/guest.atto', code='E_COPY_READONLY';
const good={status:1,signal:null,stdout:'',stderr:input+':7:5: '+code+': shared descendant\n'};
test('exact input and diagnostic code required',()=>{
  assert.equal(validRejection(input,code,good,false),true);
  assert.equal(validRejection(input,code,{...good,stderr:input+': 7:5: '+code+': shared descendant\n'},false),true);
  for(const stderr of [input+':  7:5: E_COPY_READONLY: extra space',input+':7:5: E_COPY_READONLY_SLOT: wrong code',input+':7:5: E_TYPE: mentions E_COPY_READONLY',input+'.bak:7:5: E_COPY_READONLY: wrong file',good.stderr+'extra diagnostic\n',input+':7:5: E_COPY_READONLY']) {
    assert.equal(validRejection(input,code,{...good,stderr},false),false);
  }
});
test('compiler crash, usage failure and artifact never count as rejection',()=>{
  for(const run of [{...good,status:0},{...good,status:2},{...good,status:101},{...good,status:null,signal:'SIGKILL'},{...good,error:new Error('timeout')},{...good,stderr:null}]) {
    assert.equal(validRejection(input,code,run,false),false);
  }
  assert.equal(validRejection(input,code,good,true),false);
});
test('reject unexpected stdout and additional blank diagnostics',()=>{
  for(const stdout of ['compiled\n', ' ', null, undefined]) {
    assert.equal(validRejection(input,code,{...good,stdout},false),false);
  }
  for(const stderr of [good.stderr+'\n',good.stderr+' \n',good.stderr+'\r\n',good.stderr.replace('\n','\r')]) {
    assert.equal(validRejection(input,code,{...good,stderr},false),false);
  }
  assert.equal(validRejection(input,code,{...good,stderr:good.stderr.trimEnd()},false),true);
  assert.equal(validRejection(input,code,{...good,stderr:good.stderr.replace('\n','\r\n')},false),true);
});

// Independent Cartesian oracle exercises the imported actual harness helper.
function verify(validate){
 const paths=[["/tmp/guest.atto",true],["C:\\tmp\\guest.atto",true],["/tmp/é file.atto",true],["",false],["/tmp/a\nb.atto",false],["a\0b",false]];
 const coords=[["7:5",true],["1:1",true],["9007199254740991:1",true],["0:5",false],["7:0",false],["07:5",false],["7:05",false],["9007199254740992:1",false],["7:9007199254740992",false],["-1:1",false],["1.0:1",false]];
 const endings=[["",true],["\n",true],["\r\n",true],["\n\n",false],["\r",false],["\nextra",false],["\0",false]];
 const messages=[["shared descendant",true],["é 😀",true],[" ",false],["",false],["\tword",false],["x\ry",false]];
 const codes=[["E_COPY_READONLY",true],["E_COPY_READONLY_SLOT",false],["E_TYPE",false],["E_copy_readonly",false]];
 let cases=0,accepted=0,denied=0;
 for(const [input,p] of paths)for(const [coord,c] of coords)for(const space of [""," ","  "])for(const [end,e] of endings)for(const [msg,m] of messages)for(const [code,k] of codes){
  const expected=p&&c&&e&&m&&k&&space!=="  ";
  const got=validate(input,"E_COPY_READONLY",{status:1,signal:null,stdout:'',stderr:input+":"+space+coord+": "+code+": "+msg+end},false);
  if(got!==expected)throw Error("oracle mismatch "+JSON.stringify({input,coord,space,end,msg,code,got,expected}));
  cases++;if(got)accepted++;else denied++;
 }
 const good={status:1,signal:null,stdout:'',stderr:"/tmp/guest.atto:7:5: E_COPY_READONLY: shared descendant\n"};
 let controls=0;
 for(const run of [{...good,stdout:"unexpected"},{...good,stdout:" "},{...good,stdout:null},{...good,stdout:undefined},null,undefined,{...good,status:0},{...good,status:2},{...good,status:101},{...good,status:"1"},{...good,status:null,signal:"SIGKILL"},{...good,signal:undefined},{...good,error:new Error("timeout")},{...good,error:false},{...good,stderr:null},{...good,stderr:good.stderr.replace("/tmp/guest.atto","/tmp/guest.atto.bak")}]){
 if(validate("/tmp/guest.atto","E_COPY_READONLY",run,false))throw Error("invalid run");controls++;
 }
 for(const artifact of [true,undefined,null,0,"false",{}]){if(validate("/tmp/guest.atto","E_COPY_READONLY",good,artifact))throw Error("invalid artifact");controls++;}
 for(const expected of [null,["E_COPY_READONLY"],"E_TYPE","","E_COPY_READONLY\n"]){if(validate("/tmp/guest.atto",expected,good,false))throw Error("invalid code");controls++;}
 return {cases,accepted,denied,controls};
}
test('strict receipt grammar and process evidence',()=>{
  assert.deepEqual(verify(validRejection),{"cases":33264,"accepted":108,"denied":33156,"controls":27});
});
