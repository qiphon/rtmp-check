const $ = id => document.getElementById(id)
const labels = ['地址预检','网络可达性','协议握手','业务推流','媒体校验','服务端诊断']
const names = {PASS:'通过',FAIL:'失败',SKIP:'跳过',WARN:'告警',INCONCLUSIVE:'尚未验证',PASS_WITH_WARNINGS:'通过，有告警'}
let report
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
$('mode').onchange=()=>{
  const mode=$('mode').value
  $('run').textContent={safe:'检查链路 →',original:'验证推流 · 3 秒',test:'验证测试流 · 8 秒'}[mode]
  $('publish').hidden=mode!=='safe'
  $('keyHint').textContent=mode==='original'
    ? '将向原流发布测试音视频。请先停止使用相同推流码的 OBS 或其他推流软件。'
    : '检查链路不发送音视频。按 OBS 分别填写服务器地址和推流码，点击「验证推流」并确认后才会实际发布。'
  $('test').required=mode==='test'
  $('test').hidden=!$('test').required
  $('keyRow').hidden=$('keyHint').hidden=$('test').required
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
    dialog.oncancel=e=>{e.preventDefault();finish(false)}
    dialog.showModal()
  })
}
document.querySelector('form').onsubmit=async e=>{
  e.preventDefault()
  const mode=e.submitter===$('publish')?'original':$('mode').value
  const args={url:$('url').value.trim(),input:$('input').value.trim()||null,test:mode==='test'?$('test').value.trim():null,original:mode==='original',confirmed:false}
  args.stream_key=$('streamKey').value.trim()||null
  args.network={trace:$('trace').value,mtr:$('mtr').checked,rdns:$('rdns').checked,
    online_geo:$('geo').value==='online',mmdb:$('geo').value==='local'?$('mmdb').value.trim():null,
    resolver:$('resolver').value.trim()||null,trace_index:Number($('index').value)}
  const parts=args.url.split('?')[0].replace(/^rtmps?:\/\//i,'').split('/').slice(1)
  if(args.original&&!args.stream_key&&(parts.filter(Boolean).length<2||!parts.at(-1))){
    $('streamKey').setCustomValidity('请填写 OBS 推流码或完整推流地址。只测域名请使用「检查链路」。')
    $('streamKey').reportValidity()
    $('streamKey').setCustomValidity('')
    return
  }
  if(mode!=='safe'){
    $('risk').textContent=(args.original?'将向原流推送 3 秒测试画面和声音。请先停止同一推流码的 OBS 推流，以免抢占直播。':'将向测试流推送 8 秒。')+'可能触发录制、转码、计费与告警。流由服务端按既定策略回收。'
    if(!await confirmPush())return
    args.confirmed=true
  }
  const controls=[...e.target.elements]
  controls.forEach(el=>el.disabled=true)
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
    renderPath(report.evidence?.find(e=>e.type==="route"))
    $('status').parentElement.className=report.overall
    const linkOnly=report.overall==='INCONCLUSIVE'&&!report.failure_code&&
      report.checks[2]?.status==='PASS'&&report.checks[3]?.status==='SKIP'&&
      report.warning_codes.includes('PUSH_NOT_EXECUTED')
    $('status').textContent=linkOnly?'链路通过 · 未执行推流'
      :[names[report.overall],report.failure_code,'置信度 '+report.confidence].filter(Boolean).join('　')
    $('advice').textContent=linkOnly
      ? '服务器尚未收到发布请求。填写 OBS 的服务器地址和推流码，点击「验证推流」并确认。若 OBS 正在直播，请改用独立测试流。'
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
  }finally{if($('logPanel').open)refreshLogs();controls.forEach(el=>el.disabled=false);networkControls()}
}
$('save').onclick=async()=>{
  try{
    await window.__TAURI__.core.invoke('export_report',{data:JSON.stringify(report,null,2)})
    $('save').textContent='已保存至下载目录'
  }catch{logError('export');$('save').textContent='保存失败，重试'}
}

function networkControls(){
  const off=!$('trace').value
  for(const id of ['index','mtr','rdns','geo']) $(id).disabled=off
  $('mmdb').hidden=off||$('geo').value!=='local'
  $('mmdb').required=!$('mmdb').hidden
}
$('trace').onchange=$('geo').onchange=networkControls
networkControls()
function renderPath(path){
  $('path').hidden=!path
  $('hops').replaceChildren()
  if(!path)return
  $('engine').textContent=[path.engine,path.protocol?.toUpperCase(),path.target].filter(Boolean).join('  ·  ')
  $('pathSummary').textContent=path.detail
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
  const panel=$('logText')
  try{
    panel.textContent=await window.__TAURI__.core.invoke('logs')
    panel.scrollTop=panel.scrollHeight
  }catch{panel.textContent='无法读取日志，请检查本地日志目录权限。'}
}
$('logPanel').ontoggle=()=>{if($('logPanel').open)refreshLogs()}
$('refreshLogs').onclick=refreshLogs
