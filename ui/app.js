const $ = id => document.getElementById(id)
const labels = ['地址预检','网络可达性','协议握手','业务推流','媒体校验','服务端诊断']
const names = {PASS:'通过',FAIL:'失败',SKIP:'跳过',WARN:'告警',INCONCLUSIVE:'尚未验证',PASS_WITH_WARNINGS:'通过，有告警'}
let report
let logRequest=0
let activeCheck
function render(checks = []) {
  $('stages').replaceChildren(...labels.map((label,i)=>{
    const item = checks[i]
    const row = document.createElement('div')
    const values = ['ABCDEF'[i],label,item?.detail || '—',names[item?.status] || '待检查']
    ;['i','b','span','em'].forEach((tag,index)=>{
      const el = document.createElement(tag)
      el.textContent = values[index]
      if(tag==='em') el.className = item?.status || ''
      row.append(el)
    })
    return row
  }))
}
render()
function canPublish(){
  const parts=$('url').value.trim().split('?')[0].replace(/^rtmps?:\/\//i,'').split('/').slice(1)
  return !!$('streamKey').value.trim() || (parts.filter(Boolean).length>=2 && !!parts.at(-1))
}
function updateMode(){
  const mode=$('mode').value
  const independent=mode==='test'||mode==='stability'
  $('run').textContent={auto:canPublish()?'检测并试推 →':'一键检测 →',safe:'仅测链路 →',original:'验证推流 · 3 秒',test:'验证测试流 · 8 秒',stability:'测试稳定性 →'}[mode]
  $('urlLabel').textContent=independent?'原推流地址':'推流地址'
  $('keyRow').querySelector('label').textContent=independent?'原推流码':'推流码'
  $('keyHint').textContent=independent&&!canPublish()?
    (mode==='stability'?'稳定性测试须提供原推流码或完整原流地址，以核对独立测试流。':'缺少原推流码，无法判断测试地址是否为原流别名。请核对后再试推。'):
    independent?'原地址和原推流码用于避免误推正在直播的流。请在下方填写独立测试流的完整地址。':
    mode==='safe'?'仅检测网络和握手，不发送音视频。':
    mode==='original'||canPublish()?'确认后向原流推送 3 秒测试图和静音音轨。请先停止同一推流码的 OBS 直播。':
    '可直接检查域名。填写 OBS 推流码或完整地址后，将自动加入 3 秒图片试推。'
  $('test').required=independent
  $('test').hidden=!independent
  $('keyRow').hidden=$('auth').hidden=mode==='safe'
  $('stability').hidden=$('stability').disabled=mode!=='stability'
}
function changeTarget(){
  $('username').value=$('password').value=''
  $('reconnect').checked=false
  updateMode()
}
$('mode').onchange=$('streamKey').oninput=$('test').oninput=changeTarget
$('url').oninput=()=>{
  $('streamKey').value=''
  changeTarget()
}
$('resolver').oninput=changeTarget
updateMode()
function invalidField(field, message){
  field.setCustomValidity(message)
  field.reportValidity()
  field.setCustomValidity('')
}
function targetLabel(address){
  try {
    const url=new URL(/^rtmps?:\/\//i.test(address)?address:'rtmp://'+address)
    return url.protocol+'//'+url.host
  }catch{return '所填目标'}
}
function localFamily(ip){
  if(ip.split('.').length===4&&ip.split('.').every(n=>/^(0|[1-9]\d{0,2})$/.test(n)&&Number(n)<256))return 'ipv4'
  if(ip.includes(':')&&/^[\da-f:.]+$/i.test(ip)){
    try{if(new URL('http://['+ip+']/').hostname)return 'ipv6'}catch{}
  }
  return null
}
const dialog=document.querySelector('dialog')
function confirmPush(){
  return new Promise(resolve=>{
    const finish=approved=>{
      dialog.close()
      resolve(approved)
    }
    $('cancel').onclick=()=>finish(false)
    $('confirm').onclick=()=>finish(true)
    $('linkOnly').onclick=()=>finish('network')
    dialog.oncancel=e=>{e.preventDefault();finish(false)}
    dialog.showModal()
  })
}
document.querySelector('form').onsubmit=async e=>{
  e.preventDefault()
  if(activeCheck!==undefined)return
  const mode=$('mode').value
  const independent=mode==='test'||mode==='stability'
  const args={url:$('url').value.trim(),input:$('input').value.trim()||null,test:independent?$('test').value.trim():null,original:mode==='original'||(mode==='auto'&&canPublish()),confirmed:false}
  if(!args.url)return invalidField($('url'),'请填写推流地址。')
  if(independent&&!args.test)return invalidField($('test'),'请填写独立测试流完整地址。')
  args.stream_key=mode==='safe'?null:$('streamKey').value.trim()||null
  args.bind_ip=$('bindIp').value.trim()||null
  args.ip_family=$('ipFamily').value
  if(args.bind_ip){
    const family=localFamily(args.bind_ip)
    if(!family||(args.ip_family!=='auto'&&family!==args.ip_family)){
      $('network').open=true
      return invalidField($('bindIp'),family?'本地 IP 与所选地址类型不匹配。':'请输入 IPv4 或 IPv6 地址，不含方括号和端口。')
    }
  }
  args.network={trace:$('trace').value,mtr:$('mtr').checked,rdns:$('rdns').checked,
    online_geo:$('geo').value==='online',mmdb:$('geo').value==='local'?$('mmdb').value.trim():null,
    resolver:$('resolver').value.trim()||null,trace_index:Number($('index').value)}
  if((args.original||mode==='stability')&&!canPublish()){
    return invalidField($('streamKey'),'请填写 OBS 推流码或完整推流地址。')
  }
  if(args.original||args.test){
    const username=$('username').value.trim()
    const password=$('password').value
    if(Boolean(username)!==Boolean(password)){
      $('auth').open=true
      return invalidField($(username?'password':'username'),'请同时填写 Adobe / LLNW 用户名和密码，或两项都留空。')
    }
    const target=targetLabel(args.test||args.url)
    let plan=args.original?'将向原流推送 3 秒静态测试图和静音音轨。请先停止同一推流码的 OBS 推流，以免抢占直播。':'将向独立测试流推送 8 秒静态测试图和静音音轨。'
    if(mode==='test'&&!canPublish())plan+='缺少原推流码，无法判断该地址是否为原流别名。请确认不会影响正在进行的直播。'
    if(mode==='stability'){
      const [width,height]=$('resolution').value.split('x').map(Number)
      Object.assign(args,{stability:true,width,height,fps:Number($('fps').value),
        bitrate_kbps:$('bitrate').valueAsNumber,push_duration:$('duration').valueAsNumber,reconnect:$('reconnect').checked})
      plan='独立测试流将推送 '+args.push_duration+' 秒动态画面，'+width+' × '+height+'，'+args.fps+' fps，CBR '+args.bitrate_kbps+' kbps。'
      if(args.reconnect)plan+='断线后会尝试重连一次，可能再次触发开播、录制与计费。'
    }
    $('risk').textContent=plan+'推流目标为 '+target+'，使用本次通过握手的节点。'+
      (username?'已填写 Adobe / LLNW 鉴权凭据，仅用于此目标。'+(target.startsWith('rtmp:')?'RTMP 连接不加密。':''):'')+
      '可能触发录制、转码、计费与告警。流由服务端按既定策略回收。'
    const decision=await confirmPush()
    if(!decision)return
    args.confirmed=decision===true
    if(!args.confirmed){
      args.original=false
      args.stream_key=null
      args.stability=false
      args.reconnect=false
    }else if(username){
      args.username=username
      args.password=password
    }
  }
  const controls=[...e.target.elements]
  controls.forEach(el=>el.disabled=true)
  const id=crypto.getRandomValues(new Uint32Array(1))[0]
  activeCheck=id
  $('run').hidden=true
  $('stopCheck').hidden=$('stopCheck').disabled=false
  $('stopCheck').textContent=args.confirmed?'停止试推':'停止诊断'
  logRequest++
  $('refreshLogs').disabled=true
  $('logText').textContent=''
  report=undefined
  document.querySelector('#proof pre').textContent=''
  $('save').disabled=true
  $('save').textContent='导出 JSON ↓'
  $('proof').hidden=true
  $('notice').textContent=''
  $('status').parentElement.className=''
  $('status').textContent='正在诊断…'
  $('advice').textContent='本次检查最多等待 '+(args.stability?args.push_duration+40:40)+' 秒。'
  render()
  renderPath()
  renderPublish()
  try{
    report=await window.__TAURI__.core.invoke('check',{id,request:args})
    render(report.checks)
    renderPath(report.evidence)
    renderPublish(report.evidence)
    $('status').parentElement.className=report.overall
    const linkOnly=report.overall==='INCONCLUSIVE'&&!report.failure_code&&
      report.checks[2]?.status==='PASS'&&report.checks[3]?.status==='SKIP'&&
      report.warning_codes.includes('PUSH_NOT_EXECUTED')
    $('status').textContent=linkOnly?'链路通过 · 未执行推流'
      :[names[report.overall],report.failure_code,'置信度 '+report.confidence].filter(Boolean).join('　')
    $('advice').textContent=linkOnly
      ? '服务器尚未收到发布请求。使用自动检测，填写 OBS 推流码或完整推流地址后确认试推。若 OBS 正在直播，请改用独立测试流。'
      :report.suggestion
    $('notice').textContent=[report.warning_codes.join(' · '),report.side_effects_notice].filter(Boolean).join('　')
    document.querySelector('#proof pre').textContent=JSON.stringify(report,null,2)
    $('proof').hidden=false
    $('save').disabled=false
  }catch(error){
    if(error==='CHECK_CANCELLED'){
      $('status').textContent='已停止诊断'
      $('advice').textContent=args.confirmed?'已停止本地发送。停止前已送达的内容仍可能触发录制或计费。':'本次检查已停止。'
      return
    }
    logError('check')
    const code=typeof error==='string'&&/^[A-Z_]{2,40}$/.test(error)?error:'CHECK_ERROR'
    $('status').textContent='诊断未完成'
    $('advice').textContent='检查中断（'+code+'）。可直接重试，或展开下方错误日志查看详情。'
  }finally{
    activeCheck=undefined
    $('stopCheck').hidden=true
    $('run').hidden=false
    $('refreshLogs').disabled=false
    if($('logPanel').open)refreshLogs()
    controls.forEach(el=>el.disabled=false)
    updateMode()
    networkControls()
  }
}
$('stopCheck').onclick=async()=>{
  const id=activeCheck
  if(id===undefined)return
  $('stopCheck').disabled=true
  $('stopCheck').textContent='正在停止…'
  try{
    // An immediate click may arrive before the asynchronous check starts.
    // The request id prevents a late stop from affecting the next run.
    while(activeCheck===id){
      if(await window.__TAURI__.core.invoke('cancel_check',{id}))return
      await new Promise(resolve=>setTimeout(resolve,100))
    }
  }catch{
    if(activeCheck!==id)return
    $('stopCheck').textContent='重试停止'
    $('stopCheck').disabled=false
    $('advice').textContent='停止请求未送达，请重试。'
  }
}
$('save').onclick=async()=>{
  try{
    await window.__TAURI__.core.invoke('export_report',{data:JSON.stringify(report,null,2)})
    $('save').textContent='已保存至下载目录'
  }catch{logError('export');$('save').textContent='保存失败，重试'}
}

function renderPublish(evidence=[]){
  const publish=evidence.find(e=>e.type==='publish')
  $('publish').hidden=!publish
  $('metrics').replaceChildren()
  $('publishTarget').textContent=publish?.target||''
  if(!publish)return
  const metric=(label,value,unit='')=>{
    const item=document.createElement('div')
    const title=document.createElement('dt')
    title.textContent=label
    const reading=document.createElement('dd')
    reading.textContent=Number.isFinite(value)?value+unit:'—'
    item.append(title,reading)
    $('metrics').append(item)
  }
  metric('时长',publish.elapsed_ms,' ms')
  metric('已发送帧',publish.frames)
  metric('码率',publish.bitrate_kbps,' kbps')
  metric('最长写入',publish.max_write_ms,' ms')
  metric('重连次数',publish.reconnects)
  metric('丢帧',publish.dropped_frames)
}

function networkControls(){
  const off=!$('trace').value
  const protocol=$('trace').value==='all'?'ICMP / TCP / UDP':$('trace').value.toUpperCase()
  $('scope').textContent=off?'已关闭追踪':[protocol, $('index').selectedOptions[0].textContent, $('mtr').checked?'MTR × 5':'单轮', $('rdns').checked?'反向 DNS':''].filter(Boolean).join(' · ')
  for(const id of ['index','mtr','rdns','geo']) $(id).disabled=off
  $('mmdb').hidden=off||$('geo').value!=='local'
  $('mmdb').required=!$('mmdb').hidden
}
for(const id of ['trace','geo','index','mtr','rdns'])$(id).onchange=networkControls
networkControls()
function renderPath(evidence=[]){
  const paths=evidence.filter(e=>e.type==='route')
  const endpoints=evidence.filter(e=>['tcp_probe','control_443','protocol_control'].includes(e.type))
  $('path').hidden=!paths.length&&!endpoints.length
  for(const id of ['routes','controls','hops','pathSummary','engine'])$(id).replaceChildren()
  $('hops').closest('table').hidden=true
  for(const e of endpoints){
    const row=document.createElement('p')
    const hs=evidence.find(h=>h.type==='handshake'&&h.target===e.target)
    const protocol=e.protocol?.toUpperCase() || (hs?.tls?'RTMPS':hs?'RTMP':'TCP')
    const tls=typeof e.tls==='boolean'?(e.tls?'TLS 通过':'TLS 未通过'):''
    const result=hs?.detail || e.code || (e.handshake?'握手通过':'')
    row.textContent=[e.type==='tcp_probe'?'目标':'对照',protocol,e.target,e.state,e.ms+' ms',tls,result].filter(Boolean).join(' · ')
    $('controls').append(row)
  }
  $('engine').textContent=paths.length?'追踪 '+paths.length+' 条 · '+paths.filter(p=>p.reached).length+' 条终点响应':''
  const groups=new Map()
  for(const p of paths){
    const target=p.target||'未选中地址'
    if(!groups.has(target)){
      const row=document.createElement('div')
      const title=document.createElement('span')
      title.textContent=target
      row.append(title)
      groups.set(target,row)
      $('routes').append(row)
    }
    const button=document.createElement('button')
    button.type='button'
    const state=p.status==='UNAVAILABLE'?'不可用':p.status==='PARTIAL'?'部分结果':p.reached?'已到达':'未响应'
    button.textContent=[p.protocol?.toUpperCase(),state].filter(Boolean).join(' · ')
    button.className=p.reached?'PASS':'WARN'
    button.setAttribute('aria-pressed','false')
    button.onclick=()=>{
      for(const other of $('routes').querySelectorAll('button'))other.setAttribute('aria-pressed',String(other===button))
      renderHops(p)
    }
    groups.get(target).append(button)
  }
  $('routes').querySelector('button')?.click()
}
function renderHops(path){
  $('hops').replaceChildren()
  $('pathSummary').textContent=[path.target,path.protocol?.toUpperCase(),path.engine,path.detail].filter(Boolean).join(' · ')
  $('hops').closest('table').hidden=!path.hops.length
  const peak=Math.max(1,...path.hops.map(h=>h.avg_ms||0))
  const fmt=x=>Number.isFinite(x)?x.toFixed(1):'—'
  for(const h of path.hops){
    const row=$('hops').insertRow()
    const cell=value=>{const el=row.insertCell();el.textContent=value;return el}
    cell(h.ttl)
    const node=cell(h.addresses.length?'':'*')
    for(const ip of h.addresses){
      const addr=document.createElement('div')
      addr.textContent=ip
      node.append(addr)
      const info=h.nodes[ip]
      if(info){
        const note=document.createElement('small')
        note.textContent=[info.ptr,info.asn&&'AS'+info.asn,info.country,info.region,info.city,info.owner].filter(Boolean).join(' · ')
        node.append(note)
      }
    }
    cell(h.received+' / '+h.sent)
    const loss=cell(fmt(h.loss_pct)+'%')
    if(h.loss_pct>0)loss.className='WARN'
    const avg=cell(fmt(h.avg_ms))
    if(h.avg_ms!=null){
      const bar=document.createElement('progress')
      bar.max=peak
      bar.value=h.avg_ms
      avg.append(bar)
    }
    cell(fmt(h.min_ms));cell(fmt(h.max_ms));cell(fmt(h.stddev_ms))
  }
}

function logError(kind){
  try{window.__TAURI__.core.invoke('ui_error',{kind}).catch(()=>{})}catch{}
}
window.addEventListener('error',()=>logError('script'))
window.addEventListener('unhandledrejection',()=>logError('promise'))
async function refreshLogs(){
  if($('refreshLogs').disabled)return
  const request=++logRequest
  const panel=$('logText')
  let text
  try{
    text=await window.__TAURI__.core.invoke('logs')
  }catch{text='无法读取日志，请检查本地日志目录权限。'}
  if(request!==logRequest)return
  panel.textContent=text
  panel.scrollTop=panel.scrollHeight
}
$('logPanel').ontoggle=()=>{if($('logPanel').open)refreshLogs()}
$('refreshLogs').onclick=refreshLogs
