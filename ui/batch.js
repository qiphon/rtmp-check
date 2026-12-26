;(() => {
  const invoke = (name, data) => window.__TAURI__.core.invoke(name, data)
  const tabs = [$('rtmpTab'), $('httpTab')]
  const input = $('curls')
  const confirm = $('httpConfirm')
  const writes = $('includeWrites')
  let generation = 0
  let timer
  let requests = []
  let report
  let running = false

  function activate(selected) {
    if (selected.disabled || $('run').disabled) return
    for (const tab of tabs) {
      const active = tab === selected
      tab.setAttribute('aria-selected', String(active))
      tab.tabIndex = active ? 0 : -1
      $(tab.getAttribute('aria-controls')).hidden = !active
    }
    selected.focus()
  }
  for (const tab of tabs) {
    tab.onclick = () => activate(tab)
    tab.onkeydown = e => {
      if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
        e.preventDefault()
        activate(e.key === 'Home' ? tabs[0] : e.key === 'End' ? tabs[1] : tabs.find(t => t !== tab))
      }
    }
  }

  function element(parent, tag, text, className) {
    const node = document.createElement(tag)
    node.textContent = text
    if (className) node.className = className
    parent.append(node)
    return node
  }

  function resetReport() {
    report = null
    $('batchReport').hidden = true
    $('saveBatch').disabled = true
    for (const id of ['batchTitle', 'batchStats', 'batchRows', 'batchAdvice', 'batchExport']) {
      $(id).replaceChildren()
    }
  }

  input.oninput = () => {
    const revision = ++generation
    clearTimeout(timer)
    resetReport()
    requests = []
    writes.checked = false
    $('targets').replaceChildren()
    $('startBatch').disabled = true
    $('count').textContent = '最多 100 条'
    $('parseInfo').className = ''
    $('parseInfo').textContent = input.value.trim()
      ? '正在本机解析…' : '粘贴后只做本地解析，不会自动发送。内容可能含登录凭据，用完请清空。'
    if (!input.value.trim()) return
    timer = setTimeout(async () => {
      try {
        const items = await invoke('preview_http', {input: input.value})
        if (revision !== generation) return
        requests = items
        const read = requests.filter(r => r.read_only).length
        $('count').textContent = items.length + ' 条请求'
        $('parseInfo').textContent = '默认重放 ' + read + ' 条，跳过 ' + (items.length - read) +
          ' 条可能写入的请求。尚未发送。'
        $('startBatch').disabled = !requests.length
        $('batchReport').hidden = false
        $('batchTitle').textContent = '请求预览'
        $('batchStats').textContent = '按输入顺序显示，已隐藏查询参数。确认后才会开始两轮测试。'
        drawRows()
      } catch (err) {
        if (revision !== generation) return
        $('parseInfo').className = 'invalid'
        $('parseInfo').textContent = typeof err === 'string' ? err : '解析失败，请检查 cURL 格式。'
      }
    }, 250)
  }
  $('clearBatch').onclick = () => {
    input.value = ''
    input.oninput()
    input.focus()
  }

  function total() {
    const n = requests.filter(r => r.read_only || writes.checked).length
    $('sendBatch').disabled = !n
    $('requestTotal').textContent = n ? '每轮最多 ' + n + ' 条，共最多发送 ' + 2 * n + ' 次。' : '没有可重放的读取类请求。'
  }
  writes.onchange = total
  $('startBatch').onclick = () => {
    if (!requests.length || running || !$('parallelism').reportValidity()) return
    const origins = new Map()
    for (const r of requests) origins.set(r.origin, (origins.get(r.origin) || 0) + 1)
    $('targets').replaceChildren()
    for (const [host, count] of origins) element($('targets'), 'li', host + ' · ' + count + ' 条')
    $('confirmText').textContent = '先逐条执行，再以最多 ' + $('parallelism').value + ' 个并发重放。请确认以下目标均获授权。' +
      (requests.some(r => r.credentials) ? '请求包含 Cookie 或授权头，将随原请求发送。' : '')
    $('writeOption').hidden = requests.every(r => r.read_only)
    writes.checked = false
    total()
    confirm.showModal()
  }
  $('backBatch').onclick = () => confirm.close()
  $('stopBatch').onclick = async () => {
    try { await invoke('cancel_http') }
    catch { $('batchStats').textContent = '未能停止，请等待当前请求结束。' }
  }

  const attempted = s => Number.isFinite(s?.start_ms)
  const unsent = s => s && !attempted(s)
  const ok = s => attempted(s) && !s.error && s.status >= 200 && s.status < 300
  const ms = n => Number.isFinite(n) ? n + ' ms' : '—'

  function drawRows(result) {
    const rows = $('batchRows')
    rows.replaceChildren()
    const end = Math.max(1, ...(result?.parallel || []).filter(attempted).map(s => s.start_ms + s.elapsed_ms))
    requests.forEach((r, i) => {
      const row = rows.insertRow()
      row.insertCell().textContent = i + 1
      const target = row.insertCell()
      element(target, 'b', r.method + ' ' + r.path)
      element(target, 'small', r.origin)
      for (const key of ['serial', 'parallel']) {
        const cell = row.insertCell()
        const s = result?.[key][i]
        if (!s) {
          cell.textContent = result ? '已跳过' : r.read_only ? '待检测' : '默认跳过'
          continue
        }
        if (unsent(s)) {
          cell.textContent = s.error
          continue
        }
        element(cell, 'b', [s.status, s.error].filter(Boolean).join(' · '), ok(s) ? 'good' : 'bad')
        if (s.protocol) element(cell, 'small', s.protocol)
        if (s.retry_after_seconds != null) element(cell, 'small', '建议等待 ' + s.retry_after_seconds + ' 秒')
        element(cell, 'small', ms(s.headers_ms) + ' / ' + ms(s.elapsed_ms))
      }
      const line = row.insertCell()
      const s = result?.parallel[i]
      if (!attempted(s)) return
      const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
      const bar = document.createElementNS(svg.namespaceURI, 'rect')
      const x = Math.min(98, 100 * s.start_ms / end)
      bar.setAttribute('x', x + '%')
      bar.setAttribute('width', Math.max(2, 100 * s.elapsed_ms / end) + '%')
      bar.setAttribute('height', '100%')
      bar.setAttribute('class', ok(s) ? 'good' : 'bad')
      svg.append(bar)
      line.append(svg)
      element(line, 'small', '+' + ms(s.start_ms))
    })
  }

  function explain(result, concurrency) {
    const a = result.serial.filter(attempted)
    const b = result.parallel.filter(attempted)
    const incomplete = result.serial.some(unsent) || result.parallel.some(unsent)
    const issues = [...a, ...b].filter(s => !ok(s))
    const changed = result.parallel.flatMap((s,i) => attempted(s) && ok(result.serial[i]) && !ok(s) ? [i+1] : [])
    const status = (...codes) => issues.some(s => codes.includes(s.status))
    $('batchTitle').textContent = incomplete ? '部分请求未发送，对比不完整' :
      changed.length ? changed.length + ' 条请求仅在并发轮异常' :
      issues.length ? '检测到异常，未发现仅在并发轮失败的请求' : '两轮请求均返回 2xx'
    const stats = (label, samples, all) => label + '成功 ' + samples.filter(ok).length + '/' + samples.length +
      '，超时 ' + samples.filter(s => s.timed_out).length + '，未发送 ' + all.filter(unsent).length
    $('batchStats').textContent = stats('逐条', a, result.serial) + '　' + stats('并发', b, result.parallel) +
      '　并发上限 ' + concurrency + '　默认跳过 ' + result.serial.filter(s => !s).length + ' 条'
    const tip = text => element($('batchAdvice'), 'li', text)
    if (incomplete) tip('成功率只统计已开始的请求。逐条轮未发送的请求和超时的写入类请求不会在并发轮重放。请核实写入结果后再分批测试。')
    if (b.length < 2) tip('并发轮实际执行不足两条，无法复现多请求并发。')
    if (changed.length) tip('重点查看第 ' + changed.join('、') + ' 条。降低并发数复测，并核对请求顺序、会话过期及重复请求的影响。')
    if (status(429)) tip('收到 HTTP 429。请核对网关限流规则与时间窗口，等待配额恢复后再测。')
    if (status(401,403)) tip('收到 401 或 403。核对登录状态、权限与签名有效期，确认复制的凭据仍可用。')
    if (issues.some(s => s.status >= 500)) tip('服务端返回 5xx。请按请求时间核对网关超时和上游服务错误记录。')
    if (issues.some(s => s.status >= 300 && s.status < 400)) tip('发现 3xx 响应。工具不自动跟随跳转，请检查登录跳转或浏览器缓存条件。')
    if (issues.some(s => s.error)) tip('有请求未完整执行。查看对应行错误，对照网络、证书及服务端超时设置。')
    if (!issues.length && !incomplete) tip('本次未复现 HTTP 错误。请检查浏览器控制台的跨域提示、预检请求、缓存和响应中的业务错误码。')
    else if (!$('batchAdvice').children.length) tip('请对照异常请求的参数、请求方法和服务端日志，确认接口是否接受该请求。')
  }

  $('sendBatch').onclick = async () => {
    if (running || !confirm.open || $('sendBatch').disabled) return
    const concurrency = Number($('parallelism').value)
    const http1 = $('httpProtocol').value === 'http1'
    const allowWrites = writes.checked
    confirm.close()
    writes.checked = false
    running = true
    resetReport()
    $('batchReport').hidden = false
    $('batchTitle').textContent = '正在逐条和并发重放…'
    $('batchStats').textContent = '每轮最多 90 秒。停止后，已送达的请求仍可能在服务端执行。'
    const controls = [input, $('clearBatch'), $('httpProtocol'), $('parallelism'), $('rtmpTab')]
    controls.forEach(el => el.disabled = true)
    $('stopBatch').hidden = false
    $('startBatch').hidden = true
    try {
      const started = new Date().toISOString()
      const result = await invoke('run_http', {input: input.value, concurrency, writes: allowWrites, http1})
      drawRows(result)
      explain(result, concurrency)
      report = {started, concurrency, http1, writes: allowWrites,
        requests: requests.map(({method, origin}, i) => ({index:i+1,method,origin})),
        ...result, conclusion:$('batchTitle').textContent,
        advice:Array.from($('batchAdvice').children, el => el.textContent)}
      $('saveBatch').disabled = false
    } catch (err) {
      $('batchTitle').textContent = '对比未完成'
      $('batchStats').textContent = typeof err === 'string' ? err : '调用失败，请重新检查输入。'
    } finally {
      running = false
      $('stopBatch').hidden = true
      $('startBatch').hidden = false
      controls.forEach(el => el.disabled = false)
    }
  }
  $('saveBatch').onclick = async () => {
    const active = report
    if (!active) return
    try {
      await invoke('export_report', {data:JSON.stringify(active,null,2)})
      if (report === active) $('batchExport').textContent = '脱敏报告已保存至下载目录，保留目标域名，不含路径、查询参数、请求头及正文。'
    } catch {
      if (report === active) $('batchExport').textContent = '导出失败，请检查下载目录权限。'
    }
  }
})()
