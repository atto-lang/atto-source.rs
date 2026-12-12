// Host-only diagnostic receipt reference. No actual compiler or guest execution.
// Explicit Rust/LLVM profiles preserve the donor grammars; unknown profiles fail closed.
function validRejection(input, expected, run, artifact, profile) {
  if (profile !== "rust" && profile !== "llvm") return false;
  if (typeof input !== "string" || !input || /[\r\n\0]/.test(input)) return false;
  if (typeof expected !== "string" || !/^E_[A-Z0-9_]+$/.test(expected)) return false;
  if (!run || run.error !== undefined && run.error !== null ||
      run.signal !== null || run.status !== 1 || artifact !== false || run.stdout !== "" ||
      typeof run.stderr !== "string") return false;
  const line = run.stderr.replace(/\r?\n$/, "");
  const prefix = input + ":";
  if (/[\r\n\0]/.test(line) || !line.startsWith(prefix)) return false;
  const location = line.slice(prefix.length);
  const pattern = profile === "rust"
    ? /^ ?([1-9][0-9]*):([1-9][0-9]*): (E_[A-Z0-9_]+): \S.*$/u
    : /^([1-9][0-9]*):([1-9][0-9]*): (E_[A-Z0-9_]+): \S.*$/u;
  const m = pattern.exec(location);
  return m !== null && m[0] === location &&
    Number.isSafeInteger(Number(m[1])) && Number.isSafeInteger(Number(m[2])) &&
    m[3] === expected;
}
function verify() {
  const paths = [["/tmp/guest.atto",true],["C:\\tmp\\guest.atto",true],["/tmp/é file.atto",true],["",false],["/tmp/a\nb.atto",false],["a\0b",false]];
  const coordinates = [["7:5",true],["1:1",true],["9007199254740991:1",true],["0:5",false],["7:0",false],["07:5",false],["7:05",false],["9007199254740992:1",false],["7:9007199254740992",false],["-1:1",false],["1.0:1",false]];
  const suffixes = [["",true],["\n",true],["\r\n",true],["\n\n",false],["\r",false],["\nextra",false],["\0",false]];
  const messages = [["shared descendant",true],["é 😀",true],[" ",false],["",false],["\tword",false],["x\ry",false]];
  const codes = [["E_COPY_READONLY",true],["E_COPY_READONLY_SLOT",false],["E_TYPE",false],["E_copy_readonly",false]];
  let checks=0,accepted=0,rejected=0,profileCounts={rust:0,llvm:0};
  for (const profile of ["rust","llvm"])
    for (const [input,p] of paths)
      for (const [loc,l] of coordinates)
        for (const space of [""," ","  "])
          for (const [ending,e] of suffixes)
            for (const [msg,m] of messages)
              for (const [code,c] of codes) {
                const want=p&&l&&e&&m&&c&&(space===""||(profile==="rust"&&space===" "));
                const run={status:1,signal:null,stdout:'',stderr:input+":"+space+loc+": "+code+": "+msg+ending};
                const got=validRejection(input,"E_COPY_READONLY",run,false,profile);
                if(got!==want)throw Error(JSON.stringify({profile,input,loc,space,ending,msg,code,got,want}));
                checks++;profileCounts[profile]++;if(got)accepted++;else rejected++;
              }
  const good={status:1,signal:null,stdout:'',stderr:"/tmp/guest.atto:7:5: E_COPY_READONLY: shared descendant\n"};
  let negative=0;
  for(const profile of ["rust","llvm"]){
    for(const run of [{...good,stdout:"unexpected"},{...good,stdout:" "},{...good,stdout:null},{...good,stdout:undefined},null,undefined,{...good,status:0},{...good,status:2},{...good,status:101},{...good,status:"1"},{...good,status:null,signal:"SIGKILL"},{...good,signal:undefined},{...good,error:new Error("timeout")},{...good,error:false},{...good,stderr:null},{...good,stderr:good.stderr.replace("/tmp/guest.atto","/tmp/guest.atto.bak")}]) {
      if(validRejection("/tmp/guest.atto","E_COPY_READONLY",run,false,profile))throw Error("bad run accepted");negative++;
    }
    for(const artifact of [true,undefined,null,0,"false",{}]){if(validRejection("/tmp/guest.atto","E_COPY_READONLY",good,artifact,profile))throw Error("bad artifact accepted");negative++;}
    for(const expected of [null,["E_COPY_READONLY"],"E_TYPE","", "E_COPY_READONLY\n"]){if(validRejection("/tmp/guest.atto",expected,good,false,profile))throw Error("bad expected accepted");negative++;}
  }
  return {checks,accepted,rejected,profileCounts,negative};
}
console.log(JSON.stringify(verify(),null,2));
