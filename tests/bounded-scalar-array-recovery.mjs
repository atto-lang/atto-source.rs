// A bad `a[i]` is a contained trap (atto-spec language/safe-collection-access-target-v1.md):
// `finally` runs and sees unchanged storage, `catch` does not run, and the panic code is 10.
import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
const cli=process.env.ATTOC||fileURLToPath(new URL('../target/debug/attoc',import.meta.url));
const work=await mkdtemp(join(tmpdir(),'atto-array-recovery-'));
const input=join(work,'guest.atto'),output=join(work,'guest.wasm');
async function run(index,n,prefix=false){
    const values=Array.from({length:n},(_,i)=>BigInt(i*17+3));
    const valid=index>=0n&&index<BigInt(n);
    const after=values.slice();
    if(prefix)after[0]=77n;
    if(valid)after[Number(index)]=42n;
    if(prefix&&valid)after[0]=88n;
    const observed=values.map((_,i)=>'stdio.println(slots['+i+']);').join(' ');
    const laterIndex=prefix?n-1:0;
    const later=n?'slots['+laterIndex+'] = 99; '+observed:'';
    const final=after.slice();if(n)final[laterIndex]=99n;
    const cleanup=['finally',...after.map(String)];
    const want=(valid?['accepted',...cleanup,...after.map(String),...final.map(String)]:cleanup).join('\n')+'\n';
    const source='fnc selector(): int { return '+index+'; } pub fnc main(): void { val Array<int> slots = ['+values.join(',')+']; val int i = selector(); try { '+(prefix?'slots[0] = 77; ':'')+'slots[i] = 42; '+(prefix?'slots[0] = 88; ':'')+'stdio.println("accepted"); } catch (err) { stdio.println("caught"); } finally { stdio.println("finally"); '+observed+' } '+observed+' '+later+' return; }';
    await execute(source,want,'index='+index+' length='+n+' prefix='+prefix,valid?0:10);
}
async function execute(source,want,context,panic=0){
    await writeFile(input,source);await rm(output,{force:true});
    const r=spawnSync(cli,[input,'-o',output],{encoding:'utf8',timeout:30000});
    assert.ifError(r.error);assert.equal(r.status,0,r.stderr);
    const bytes=await readFile(output);assert.ok(WebAssembly.validate(bytes));
    const module=new WebAssembly.Module(bytes);
    let memory,stdout='';
    const imports={print_i64:v=>{stdout+=String(v)},print_str:(p,n)=>{stdout+=new TextDecoder('utf-8',{fatal:true}).decode(new Uint8Array(memory.buffer,p,n))},print_newline:()=>{stdout+='\n'}};
    for(const i of WebAssembly.Module.imports(module)){assert.equal(i.module,'atto');assert.equal(i.kind,'function');assert.ok(Object.hasOwn(imports,i.name));}
    const guest=new WebAssembly.Instance(module,{atto:imports});memory=guest.exports.memory;
    if(panic)assert.throws(()=>guest.exports.main(),WebAssembly.RuntimeError,context);
    else assert.equal(guest.exports.main(),0n);
    assert.equal(guest.exports.panic_code.value,panic,context);
    assert.equal(stdout,want,context);
}
try{
    let accepted=0,rejected=0;
    for(let n=0;n<=32;n++){
        for(let i=0;i<n;i++){await run(BigInt(i),n);accepted++;}
        for(const i of [-1n,BigInt(n),2147483648n,4294967296n,-4294967296n,-9223372036854775808n,9223372036854775807n]){
            await run(i,n);rejected++;
        }
    }
    assert.equal(accepted,528);assert.equal(rejected,231);
    console.log('RUST_ARRAY_RECOVERY_GUEST_PASS accepted='+accepted+' rejected_preserved='+rejected);
    // Prior successful write must survive a rejected attempt in the same
    // try; the suffix must be skipped. Accepted path executes the suffix.
    let prefixAccepted=0,prefixRejected=0;
    for(let n=1;n<=32;n++){
        for(const i of new Set([0n,BigInt(n-1)])){
            await run(i,n,true);prefixAccepted++;
        }
        for(const i of [-1n,BigInt(n),2147483648n,4294967296n,-4294967296n,-9223372036854775808n,9223372036854775807n]){
            await run(i,n,true);prefixRejected++;
        }
    }
    assert.equal(prefixAccepted,63);assert.equal(prefixRejected,224);
    console.log('RUST_ARRAY_PREFIX_RECOVERY_GUEST_PASS accepted='+prefixAccepted+' rejected_prefix_preserved='+prefixRejected);

    // Observe actual storage in the handler and in cleanup, not just after
    // recovery. Deliberately write overlapping cells across phases, including
    // one-cell arrays; preserve all other cells and exact i64 payloads.
    let handlerAccepted=0,handlerRejected=0;
    for(let n=1;n<=32;n++){
        const init=Array.from({length:n},(_,k)=>BigInt(k*17+3));
        const last=n-1;
        for(const i of [...new Set([0n,BigInt(last)]),-1n,BigInt(n),2147483648n,4294967296n,-4294967296n,-9223372036854775808n,9223372036854775807n]){
            const valid=i>=0n&&i<BigInt(n);
            const state=init.slice();
            const trace=[];
            state[0]=-9223372036854775808n;
            if(valid){
                state[Number(i)]=9223372036854775807n;
                trace.push('ok ✓',String(state[0]),String(state[last]));
                state[last]=-9007199254740993n;
                handlerAccepted++;
            }else{
                // The handler must not run, so its write must not show up either.
                handlerRejected++;
            }
            trace.push('finally Ω',String(state[0]),String(state[last]));
            if(valid){
                state[0]=-7n;
                trace.push(...state.map(String));
                state[last]=123n;
                trace.push(...state.map(String));
            }
            const observed=init.map((_,k)=>'stdio.println(slots['+k+']);').join(' ');
            const pair='stdio.println(slots[0]); stdio.println(slots['+last+']); ';
            const program='fnc selector(): int { return '+i+'; } pub fnc main(): void { val Array<int> slots = ['+init.join(',')+']; val int index = selector(); try { slots[0] = -9223372036854775808; slots[index] = 9223372036854775807; stdio.println("ok ✓"); '+pair+'slots['+last+'] = -9007199254740993; } catch (Error err) { stdio.println("caught é😀"); '+pair+'slots['+last+'] = 9007199254740993; } finally { stdio.println("finally Ω"); '+pair+'slots[0] = -7; } '+observed+' slots['+last+'] = 123; '+observed+' return; }';
            await execute(program,trace.join('\n')+'\n','handler/cleanup length='+n+' index='+i,valid?0:10);
        }
    }
    assert.equal(handlerAccepted,63);assert.equal(handlerRejected,224);
    console.log('RUST_ARRAY_HANDLER_CLEANUP_GUEST_PASS accepted='+handlerAccepted+' rejected='+handlerRejected);
    // The bounded path ends at 128 statements and 32 elements. Larger programs
    // take the ordinary path, which needs `catch (Error err)`.
    const boundary=(count,init='3')=>'fnc selector(): int { return 0; } pub fnc main(): void { val Array<int> slots = ['+init+']; val int i = selector(); try { '+ 'slots[i] = 42; '.repeat(count)+' } catch (Error err) {} finally {} stdio.println(slots[0]); return; }';
    for(const [count,length] of [[128,1],[129,1],[1,32],[1,33]])
        await execute(boundary(count,Array(length).fill(3).join(',')),'42\n',count+' statements, '+length+' elements');
    const base='fnc selector(): int { return -1; } pub fnc main(): void { val Array<int> slots = [3]; val int i = selector(); try { slots[i] = 42; } catch (Error err) { stdio.println("caught"); } finally { stdio.println("finally"); } return; }';
    const rejects=[
        [base.replace('catch (Error err)','catch (Error slots)'),'E_RESERVED'],
        [base.replace('catch (Error err)','catch (Error i)'),'E_RESERVED'],
        [base.replace('catch (Error err)','catch (Error selector)'),'E_RESERVED'],
        [base.replace('catch (Error err)','catch (Error stdio)'),'E_RESERVED'],
        [base.replace('stdio.println("finally");','slots[1] = 9;'),'E_LAYOUT_BOUNDS'],
        [base.replace('stdio.println("caught");','stdio.println(err);'),null],
        [base.replace('stdio.println("finally");','return;'),null],
        [base.replace('return; }','return; } extra'),null],
    ];
    for(const [src,code] of rejects){
        assert.notEqual(src,base);
        await writeFile(input,src);await rm(output,{force:true});
        const r=spawnSync(cli,[input,'-o',output],{encoding:'utf8',timeout:30000});
        assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.status,1,r.stderr);
        assert.ok(r.stderr.trim());
        if(code)assert.ok(r.stderr.includes(code),r.stderr);
        await assert.rejects(readFile(output),{code:'ENOENT'});
    }
    console.log('RUST_ARRAY_RECOVERY_LIMIT_PASS boundary=4 negative_no_artifact='+rejects.length);
}finally{await rm(work,{recursive:true,force:true});}
