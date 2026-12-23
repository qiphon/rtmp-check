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
  $('test').required=$('mode').value==='test'
  $('test').hidden=!$('test').required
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
  const mode=$('mode').value
  const args={url:$('url').value.trim(),input:$('input').value.trim()||null,test:mode==='test'?$('test').value.trim():null,original:mode==='original',confirmed:false}
  if(mode!=='safe'){
    $('risk').textContent=(args.original?'将向原流推送 3 秒。':'将向测试流推送 8 秒。')+'可能触发录制、转码、计费与告警。流由服务端按既定策略回收。'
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
  try{
    report=await window.__TAURI__.core.invoke('check',args)
    render(report.checks)
    $('status').parentElement.className=report.overall
    $('status').textContent=[names[report.overall],report.failure_code,'置信度 '+report.confidence].filter(Boolean).join('　')
    $('advice').textContent=report.suggestion
    $('notice').textContent=[report.warning_codes.join(' · '),report.side_effects_notice].filter(Boolean).join('　')
    document.querySelector('pre').textContent=JSON.stringify(report,null,2)
    $('proof').hidden=false
    $('save').disabled=false
  }catch{
    $('status').textContent='诊断未完成'
    $('advice').textContent='无法调用本机诊断引擎，请重新打开桌面应用。'
  }finally{controls.forEach(el=>el.disabled=false)}
}
$('save').onclick=async()=>{
  try{
    await window.__TAURI__.core.invoke('export_report',{data:JSON.stringify(report,null,2)})
    $('save').textContent='已保存至下载目录'
  }catch{$('save').textContent='保存失败，重试'}
}
