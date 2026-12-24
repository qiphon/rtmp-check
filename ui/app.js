const $ = id => document.getElementById(id)
const labels = ['地址预检','网络可达性','协议握手','业务推流','媒体校验','服务端诊断']
const names = {PASS:'通过',FAIL:'失败',SKIP:'跳过',WARN:'告警',INCONCLUSIVE:'尚未验证',PASS_WITH_WARNINGS:'通过，有告警'}
let report
let logRequest=0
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
  $('run').textContent={auto:canPublish()?'检测并试推 →':'一键检测 →',safe:'仅测链路 →',original:'验证推流 · 3 秒',test:'验证测试流 · 8 秒'}[mode]
  $('keyHint').textContent=mode==='safe'?'仅检测网络和握手，不发送音视频。':
    mode==='original'||canPublish()?'确认后向原流推送 3 秒测试图和静音音轨。请先停止同一推流码的 OBS 直播。':
    '可直接检查域名。填写 OBS 推流码或完整地址后，将自动加入 3 秒图片试推。'
  $('test').required=mode==='test'
  $('test').hidden=!$('test').required
  $('keyRow').hidden=$('keyHint').hidden=$('test').required
}
$('mode').onchange=$('url').oninput=$('streamKey').oninput=updateMode
updateMode()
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
  const mode=$('mode').value
  const args={url:$('url').value.trim(),input:$('input').value.trim()||null,test:mode==='test'?$('test').value.trim():null,original:mode==='original'||(mode==='auto'&&canPublish()),confirmed:false}
  args.stream_key=$('streamKey').value.trim()||null
  args.network={trace:$('trace').value,mtr:$('mtr').checked,rdns:$('rdns').checked,
    online_geo:$('geo').value==='online',mmdb:$('geo').value==='local'?$('mmdb').value.trim():null,
    resolver:$('resolver').value.trim()||null,trace_index:Number($('index').value)}
  if(args.original&&!canPublish()){
    $('streamKey').setCustomValidity('请填写 OBS 推流码或完整推流地址。')
    $('streamKey').reportValidity()
    $('streamKey').setCustomValidity('')
    return
  }
  if(args.original||args.test){
    $('risk').textContent=(args.original?'将向原流推送 3 秒静态测试图和静音音轨。请先停止同一推流码的 OBS 推流，以免抢占直播。':'将向独立测试流推送 8 秒静态测试图和静音音轨。')+'可能触发录制、转码、计费与告警。流由服务端按既定策略回收。'
    const decision=await confirmPush()
    if(!decision)return
    args.confirmed=decision===true
    if(!args.confirmed)args.original=false
  }
  const controls=[...e.target.elements]
  controls.forEach(el=>el.disabled=true)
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
  $('advice').textContent='本次检查最多等待 40 秒。'
  render()
  renderPath()
  try{
    report=await window.__TAURI__.core.invoke('check',{request:args})
    render(report.checks)
    renderPath(report.evidence)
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
    logError('check')
    const code=typeof error==='string'&&/^[A-Z_]{2,40}$/.test(error)?error:'CHECK_ERROR'
    $('status').textContent='诊断未完成'
    $('advice').textContent='检查中断（'+code+'）。可直接重试，或展开下方错误日志查看详情。'
  }finally{
    $('refreshLogs').disabled=false
    if($('logPanel').open)refreshLogs()
    controls.forEach(el=>el.disabled=false)
    networkControls()
  }
}
$('save').onclick=async()=>{
  try{
    await window.__TAURI__.core.invoke('export_report',{data:JSON.stringify(report,null,2)})
    $('save').textContent='已保存至下载目录'
  }catch{logError('export');$('save').textContent='保存失败，重试'}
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
