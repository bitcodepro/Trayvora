import fs from 'node:fs';
import {join} from 'node:path';
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {setTimeout as wait} from 'node:timers/promises';

import http from 'node:http';



import {spawn} from 'node:child_process';
const e=process.env, root=e.CLI_CHECK_ROOT, profile=join(root,'profile');
assert.equal(root,join(process.cwd(),'.runtime', 'wb-'+e.TEST_ID));
assert.match(e.TEST_ID,/^[a-f0-9]{32}$/);
fs.mkdirSync(root);
const requests=[];
const server=http.createServer(async(req,res)=>{
 let body='';for await(const piece of req)body+=piece;
 const updated=body.includes('followup_491');
 const first=body.includes('initial_742');
 requests.push([req.url.split('?')[0],first,updated]);
 if(body.includes('initial_742 cancel'))await wait(12000);else if(first&&!updated)await new Promise(r=>setTimeout(r,3600));
 const token=updated?'SECOND_OK':'FIRST_OK';
 const lines=obj=>'event: '+obj.type+'\ndata: '+JSON.stringify(obj)+'\n\n';
 if(req.url.includes('/responses')){
  const msg={type:'message',id:'msg-local-'+requests.length,role:'assistant',status:'completed',content:[{type:'output_text',text:token,annotations:[]}]};
  const response={id:'resp-local-'+requests.length,object:'response',created_at:1740000000,model:'gpt-5',status:'in_progress',output:[]};
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  res.end(lines({type:'response.created',response})+lines({type:'response.output_item.added',output_index:0,item:{...msg,status:'in_progress',content:[]}})+lines({type:'response.output_text.delta',item_id:msg.id,output_index:0,content_index:0,delta:token})+lines({type:'response.output_item.done',output_index:0,item:msg})+lines({type:'response.completed',response:{...response,status:'completed',output:[msg],usage:{input_tokens:1,output_tokens:1,total_tokens:2}}}));return;
 }
 if(req.url.includes('/messages')){
   const msg={id:'msg_fixture',type:'message',role:'assistant',model:'claude-haiku-4-5',content:[],stop_reason:null,stop_sequence:null,usage:{input_tokens:1,output_tokens:0}};
   if(JSON.parse(body).stream){
    res.writeHead(200,{'content-type':'text/event-stream'});
    res.end(lines({type:'message_start',message:msg})+lines({type:'content_block_start',index:0,content_block:{type:'text',text:''}})+lines({type:'content_block_delta',index:0,delta:{type:'text_delta',text:token}})+lines({type:'content_block_stop',index:0})+lines({type:'message_delta',delta:{stop_reason:'end_turn',stop_sequence:null},usage:{output_tokens:1}})+lines({type:'message_stop'}));return
   }
   res.writeHead(200,{'content-type':'application/json'});res.end(JSON.stringify({...msg,content:[{type:'text',text:token}],stop_reason:'end_turn'}));return;
 }
 res.writeHead(404);res.end('{}');
});
server.listen(0,'127.0.0.1');await once(server,'listening');
const url='http://127.0.0.1:'+server.address().port;
const cwd=join(root,'unbound');
const g=join(root,'project');
const env={};
for(const key of ['SystemRoot','WINDIR','PATH','PATHEXT','OS','COMSPEC','ProgramFiles','ProgramFiles(x86)','SystemDrive','PROCESSOR_ARCHITECTURE','NUMBER_OF_PROCESSORS','PROGRAMDATA'])if(e[key])env[key]=e[key];
Object.assign(env,{USERPROFILE:join(root,'home'),HOME:join(root,'home'),CODEX_HOME:join(root,'cx'),CLAUDE_CONFIG_DIR:join(root,'cl'),TEMP:join(root,'temp'),TMP:join(root,'temp'),APPDATA:join(root,'roaming'),LOCALAPPDATA:join(root,'local'),OPENAI_BASE_URL:url+'/v1',ANTHROPIC_BASE_URL:url,ANTHROPIC_API_KEY:'offline-test-key',DISABLE_AUTOUPDATER:'1',DISABLE_TELEMETRY:'1',CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC:'1',DISABLE_ERROR_REPORTING:'1',HTTP_PROXY:'http://127.0.0.1:1',HTTPS_PROXY:'http://127.0.0.1:1',ALL_PROXY:'http://127.0.0.1:1',NO_PROXY:'localhost,127.0.0.1'});
for(const path of [cwd,g,env.HOME,env.CODEX_HOME,env.CLAUDE_CONFIG_DIR,env.TEMP,env.APPDATA,env.LOCALAPPDATA]) fs.mkdirSync(path,{recursive:true});
fs.writeFileSync(join(env.CODEX_HOME,'config.toml'),'model_provider = "localtest"\nmodel = "gpt-5"\ncheck_for_update_on_startup = false\n[model_providers.localtest]\nname = "localtest"\nbase_url = "'+url+'/v1"\nwire_api = "responses"\nrequires_openai_auth = false\nrequest_max_retries = 0\nstream_max_retries = 0\n');
const execute=async(label,exe,dir,args,input)=>{
 const n=requests.length;
 const p=spawn(exe,args,{env,cwd:dir,windowsHide:true});
 let stdout='',stderr='';
 p.stdout.on('data',d=>stdout+=d);p.stderr.on('data',d=>stderr+=d);p.stdin.on('error',()=>{});p.stdin.end(input);
 const timer=setTimeout(()=>p.kill(),30000);
 const [exit,signal]=await once(p,'exit');clearTimeout(timer);
 console.log(JSON.stringify({label,exit,signal,requests:requests.slice(n),marker:false,err:stderr.slice(0,320),last:stdout.slice(-240)}))
};
await execute('git-init',e.TEST_GIT,g,['init','-q'],'');
const net=await import('node:net');
const portProbe=net.createServer();portProbe.listen(0,'127.0.0.1');await once(portProbe,'listening');const port=portProbe.address().port;portProbe.close();
process.env.TEST_PORT=String(port);
fs.mkdirSync(profile,{recursive:true});
fs.writeFileSync(join(profile,'settings.json'),JSON.stringify({codexPath:e.TEST_CX,claudePath:e.TEST_CL,claudeProfile:env.CLAUDE_CONFIG_DIR,theme:'dark',notifyReplies:false,transcriptionBackend:'whisper'}).replace(',"transcriptionBackend":"whisper"',''));
Object.assign(env,{TRAYVORA_RUST_DATA_DIR:profile,WEBVIEW2_USER_DATA_FOLDER:join(profile,'webview'),WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-address=127.0.0.1 --remote-debugging-port='+port+' --disable-background-timer-throttling --disable-renderer-backgrounding --disable-backgrounding-occluded-windows --disable-background-networking'});
for(const key of ['USERPROFILE','ALLUSERSPROFILE','USERNAME','USERDOMAIN','LOGONSERVER','PUBLIC','CommonProgramFiles','ProgramW6432','CommonProgramFiles(x86)','CommonProgramW6432','SESSIONNAME','windir','HOMEDRIVE','HOMEPATH','COMPUTERNAME','OS']) if(e[key])env[key]=e[key];
const proc=spawn(e.TARGET_EXE,['--start-hidden'],{cwd,env,windowsHide:true,stdio:'ignore'});
const stop=()=>{if(proc.exitCode===null&&!proc.killed)proc.kill();server.closeAllConnections();server.close()};
process.on('exit',stop);
setTimeout(()=>{console.log('Aborted after timeout');process.exit(2)},235000).unref();

const start=Date.now();
let page;
for(let n=0;n<140&&!page;n++){
 try {
 const pages=await(await fetch('http://127.0.0.1:'+port+'/json/list',{signal:AbortSignal.timeout(1500)})).json();
 page=pages.find(x=>x.type==='page'&&/tauri\.localhost|tauri:/.test(x.url)&&!x.url.includes('floating'))
 }catch(e){if(n===60)console.log('waiting for webview',e.message);}
 if(!page)await wait(180);
}
if(!page){stop();throw Error('No test window')}
const ws=new WebSocket(page.webSocketDebuggerUrl);
await once(ws,'open');
let seq=0;
const pending=new Map();
ws.addEventListener('message',({data})=>{
 const {id,result,error}=JSON.parse(data);
 if(!pending.has(id))return;
 const [resolve,reject]=pending.get(id);pending.delete(id);
 if(error)reject(Error(error.message));else resolve(result);
});
const send=(method,params={})=>new Promise((resolve,reject)=>{
 const id=++seq;pending.set(id,[resolve,reject]);ws.send(JSON.stringify({id,method,params}));
 setTimeout(()=>{if(pending.delete(id))reject(Error('Timeout '+method))},15000).unref();
});
const run=async(expression)=>{
 const out=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true,userGesture:true});
 if(out.exceptionDetails)throw Error(out.exceptionDetails.exception?.description||out.exceptionDetails.text);
 return out.result.value;
};
const call=(cmd,args={})=>run("window.__TAURI_INTERNALS__.invoke("+JSON.stringify(cmd)+","+JSON.stringify(args)+")");
const until=async(predicate,label,ms=15000)=>{
 const end=Date.now()+ms;
 while(Date.now()<end){
 if(await predicate())return;
 await wait(120);
 }
 throw Error("Timeout "+label);
};
const ready=()=>until(async()=>{try{return await run("!!window.__TAURI_INTERNALS__ && !!document.querySelector('.wb')")}catch{return false}},'app startup');
const get=id=>call('get_session',{id});
const summary=s=>s.messages.map(m=>[m.role,m.agent,m.status,m.content.slice(0,56),m.error?.slice(0,130)]);
const submit=(id,agent,text,delivery={},intent='automatic')=>call('submit_message',{id,agent,text,attachmentIds:[],delivery:{next:'reply',explicit:true,...delivery},intent});
const complete=async(id,n,ms=16000)=>{
 let s;
 try{await until(async()=>{
 s=await get(id);
 if(s.messages.some(m=>['failed','error'].includes(m.status))) throw Error('Agent failure');
 return s.messages.filter(m=>m.role==='assistant'&&m.status==='complete').length>=n;
 },'finish '+id,ms)}catch(e){if(s)console.error(JSON.stringify(summary(s)),JSON.stringify(s.queue.map(x=>x.status)));throw e}
 return s;
};
const session=async(title,parent)=> (await call('create_session',{title,parent})).id;
const timer=setTimeout(()=>{console.log("Timeout overall");process.exit(1)},215000);
try {
 await ready();
 assert.equal((await call('list_sessions')).length,0);
 console.log('OK empty profile and mounted WebView2 in '+(Date.now()-start)+'ms');


const click = selector=>run("document.querySelector("+JSON.stringify(selector)+").click()");
const button = label=>"[...document.querySelectorAll('button')].find(b=>b.textContent.trim()==="+JSON.stringify(label)+" && b.offsetWidth && !b.disabled)";
const press = async label=>{
  await until(()=>run("!!"+button(label)),label);
  await run(button(label)+".click()");
};
const sessionsFolder=join(profile,'sessions');
const a=await session('Healthy record');
const b=await session('Recovery check');
const original=join(sessionsFolder,b+'.json');
const valid=fs.readFileSync(original,'utf8');
const recovery=join(sessionsFolder,b+'.recovery');
fs.writeFileSync(recovery,'{"id":"broken');
const opened=await call('discussion_index');
assert(opened.some(x=>x.id===a)&&opened.some(x=>x.id===b));
assert.equal((await get(b)).title,'Recovery check');
assert.equal(fs.readFileSync(original,'utf8'),valid);
assert((await call('history_warnings')).length);
await send('Page.reload',{ignoreCache:true});await wait(600);await ready();
await until(()=>run("document.body.innerText.includes('Recovery check') && !!document.querySelector('.history-alert')"),'recovery alert');
console.log('OK damaged recovery detected; both sessions visible and primary unchanged');
await press('Storage');
await press('Clear cache on next launch');
await until(async()=> (await call("space_report")).pending,'schedule');
await press('Cancel scheduled cleanup');
await until(async()=> !(await call("space_report")).pending,'cancel');
await click('[aria-label="Close settings"]');
await click('[aria-label="Toggle theme"]');
const theme=()=>JSON.parse(fs.readFileSync(join(profile,'settings.json'),'utf8')).theme;
await until(()=>theme()==='light','light theme');
await click('[aria-label="Toggle theme"]');
await until(()=>theme()==='dark','dark theme');
console.log('OK settings, schedule/cancel cache cleanup, theme toggle');
await run("[...document.querySelectorAll('.discussion-tree-name')].find(n=>n.textContent==='Healthy record').closest('[data-key]').click()");
await until(()=>run("!!"+button('Usage & cost').replace('b.offsetWidth','true')),'select session');

 const enterText=async (text)=>{
   await run("document.querySelector('textarea[placeholder^=Message]').focus()");
   await send("Input.insertText",{text});
   await until(()=>run("document.querySelector('textarea[placeholder^=Message]')?.value==="+JSON.stringify(text)), "draft");
   for(const type of ["keyDown","keyUp"])await send("Input.dispatchKeyEvent",{type,code:"Enter",key:"Enter",windowsVirtualKeyCode:13});
 };
 for(const name of ["Codex","Claude"]) {
   const before=requests.length;
   await click('.work-recipients [aria-label="'+name+'"]');
   await until(()=>run("!!document.querySelector('textarea[placeholder^=\"Message "+name+"\"]')"),'target '+name);
   await enterText("initial_742 cancel "+name);
   try{
     await until(()=>requests.slice(before).some(x=>x[1]),name+" receives command via Enter",23000);
     await until(()=>run("!!document.querySelector('.run-stop-agent')"),'Stop button');
     await click(".run-stop-agent");
     await until(async()=> (await get(a)).messages.some(m=>m.agent===name.toLowerCase()&&m.role==='assistant'&&!['running','pending','queued'].includes(m.status)),'stop');
     const s=await get(a);
     const last=s.messages.filter(x=>x.role==='assistant').at(-1);
     assert.match(last.status,/stop|cancel|interrupt/);
     console.log("OK Enter & Stop",name,last.status);
   }catch(err){
     console.error('UI state',await run("[...document.querySelectorAll('.history-alert,.error.notice,[role=alert]')].map(n=>n.innerText.slice(0,120))"),summary(await get(a)));
     throw err;
   }
 }

const empty=await session('Empty usage');
await send('Page.reload',{ignoreCache:true});await wait(600);await ready();
await until(()=>run("document.body.innerText.includes('Empty usage')"),'refresh after stop');
await run("[...document.querySelectorAll('.discussion-tree-name')].find(n=>n.textContent==='Empty usage').closest('[data-key]').click()");
await wait(350);
await click('[aria-label="Discussion options"]');
await press('Usage & cost');
await until(()=>run("document.body.innerText.includes('No replies in this discussion yet.')"),'usage summary');
console.log('OK discussion menu and usage');
await send('Page.reload',{ignoreCache:true});await wait(600);await ready();

 const files=200, messages=250;
 let size=0;
 for(let i=0;i<files;i++){
  const id=crypto.randomUUID();const sample={id,title:'Stress '+i,workspace:null,updatedAt:1750000000+i,messages:[]};
  for(let j=0;j<messages;j++)sample.messages.push({id:crypto.randomUUID(),role:'assistant',agent:'codex',content:'Sample text '+('e'.repeat(260))+(j===245?' keyword_probe':''),status:'complete',createdAt:sample.updatedAt+j});
  const bytes=JSON.stringify(sample);size+=bytes.length;fs.writeFileSync(join(sessionsFolder,id+'.json'),bytes);
 }
 const bench=async (name,cmd,args)=>{
 const result=await run("(async()=>{const start=performance.now(),json=await window.__TAURI_INTERNALS__.invoke("+JSON.stringify(cmd)+","+JSON.stringify(args)+");return {ms:Math.round(performance.now()-start),count:json.length}})()");
 console.log(name,result); return result.count;
 };
 console.log('Load test '+files+' chats x '+messages+' msgs = '+Math.round(size/1024/1024)+' MiB synthetic records');
 await bench('index','discussion_index',{});
 assert.equal(await bench('find 1','discussion_rows',{query:'keyword_probe'}),files);
 assert.equal(await bench('find 2','discussion_rows',{query:'not_in_any_record'}),0);

 await call('delete_session',{id:b});
 for (const extension of ['json','recovery','backup','damaged-recovery','damaged-primary']) {
   assert(!fs.existsSync(join(sessionsFolder,b+'.'+extension)),extension+' not deleted');
 }
 assert(!(await call('discussion_rows',{query:'Recovery check'})).some(x=>x.id===b));
 assert.equal((await get(a)).title,'Healthy record');
 console.log('OK delete repaired chat + remove indexed text');

const blocked=await session("Missing project");
const vanished=join(root,"vanished");
fs.mkdirSync(vanished);
await call("set_workspace",{id:blocked,workspace:vanished});
fs.renameSync(vanished,join(root,"renamed"));
assert.equal(await call("delivery_check",{id:blocked,agent:"codex",text:"workspace",delivery:{next:"reply",explicit:true}}),"workspace");
assert.equal((await get(blocked)).messages.length,0);
console.log("OK missing workspace blocked before sending");
const baseline=requests.length;
const project=await session('Live Claude');
await call('set_workspace',{id:project,workspace:g});
await submit(project,'claude','initial_742');
await until(()=>requests.slice(baseline).some(x=>x[1]&&x[0].includes('messages')),'Claude request');
const uiAt=performance.now();
const update=await submit(project,'claude','followup_491');
console.log('Claude followup',update.kind,'delay ms',Math.round(performance.now()-uiAt),'early log',JSON.stringify(summary(await get(project))));
await until(async()=> {const s=await get(project);return s.messages.some(x=>x.role==='assistant'&&x.status!=='running') && !(s.messages.some(x=>x.status==='queued'||x.status==='running'))},'Claude finish',50000);
console.log('Claude result',JSON.stringify(summary(await get(project))),requests);
assert.equal(update.kind,'updated');
assert((await get(project)).messages.some(m=>m.role==='assistant' && m.content.includes('SECOND_OK')));
const claudeUsage=await call("discussion_usage",{id:project});
assert(claudeUsage.some(x=>x.measured>0));
console.log('Claude usage',claudeUsage);
const startAt=requests.length;
const next=await session('Local Codex');
await call('set_workspace',{id:next,workspace:g});
assert.equal(await call('delivery_check',{id:next,agent:'codex',text:'initial_742',delivery:{next:'reply',explicit:true}}),null);
await submit(next,'codex','initial_742');
await until(()=>requests.slice(startAt).some(x=>x[1]&&x[0].includes('responses')),'Codex request');
const t=performance.now();
const codexUpdate=await submit(next,'codex','followup_491');
console.log('Codex followup',codexUpdate.kind,'delay ms',Math.round(performance.now()-t),'early log',JSON.stringify(summary(await get(next))));
assert.equal(codexUpdate.kind,"updated");
await complete(next,1,30000);
console.log('Codex result',JSON.stringify(summary(await get(next))),requests.slice(startAt));
assert(requests.slice(startAt).some(x=>x[2]));
assert((await get(next)).messages.some(m=>m.role==="assistant"&&m.content.includes("SECOND_OK")));
const usage=await call('discussion_usage',{id:next});
console.log('Codex usage',usage);
assert(usage.some(x=>x.measured>0));
const second=await session('Repo Codex');
await call('set_workspace',{id:second,workspace:g});
await submit(second,'codex','probe work discussion',{next:'discuss',rounds:1,reviewMode:'standard'});
const discussion=await complete(second,3,65000);
assert.deepEqual(discussion.messages.filter(m=>m.role==='assistant').map(m=>m.agent),['codex','claude','codex']);
console.log('OK Codex to Claude and back',JSON.stringify(summary(discussion)));
const unbound=await session('Unbound Codex');
await submit(unbound,'codex','probe work empty');
await complete(unbound,1,40000);
console.log('OK unbound local Codex');
const listHistory=chatId=>call('history_requests',{chatId,errorsOnly:false});
const recorded=await listHistory(second);
assert.equal(recorded.length,1);
const recordId=recorded[0].id;
const detail=await call('history_request',{id:recordId});
assert(detail.prompt.includes('probe work discussion') && detail.answer.includes('FIRST_OK'));
assert.equal((await call('delete_session',{id:second})).pendingCleanup,0);
assert.equal(await call('history_request',{id:recordId}),null);
assert.equal((await listHistory(second)).length,0);
assert(!(await listHistory(null)).some(row=>row.id===recordId));
assert(!(await call('history_chats')).chats.some(chat=>chat.id===second));
assert((await listHistory(next)).length>0);
console.log('OK deleted discussion removed from History, other chats retained');
} catch(e){console.error(e.message,e.stack?.split('\n').slice(1,3));process.exitCode=1}
finally{ws.close();clearTimeout(timer);stop()}