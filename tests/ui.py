"""Run with Playwright and system Chromium. Stub only the native IPC boundary."""
from pathlib import Path
from shutil import which
from playwright.sync_api import sync_playwright
with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=which("google-chrome") or which("chromium"))
    page = browser.new_page(viewport={"width": 1060, "height": 790})
    errors = []
    page.on("pageerror",lambda e:errors.append(str(e)))
    page.add_init_script("""window.calls=[];
    window.__TAURI__={core:{invoke: async (name,args)=>{
      if(name==='update_info')return {version:'1.1.0',number:'11',supported:true}
      if(name==='check_update')return window.available||null
      if(name==='update_progress')return 4096
      if(name==='install_update'){window.installed=args.build;throw '校验失败'}
      if(name==='logs'){
        if(window.delayLogs)return new Promise(resolve=>window.oldLogs=resolve)
        return window.failCheck?'WORKER_EXIT':'CHECK_RETURNED'
      }
      if(name==='ui_error')return
      if(name==='check')args=args.request
      window.calls.push({name,args})
      if(name==='export_report')return
      if(window.failCheck)throw 'WORKER_EXIT'
      if(window.delayCheck)await new Promise(resolve=>window.finishCheck=resolve)
      return {checks:[{},{},{status:"PASS"},{status:"SKIP"}],overall:"INCONCLUSIVE",
      confidence:"low",warning_codes:["PUSH_NOT_EXECUTED"],
      suggestion:"mock",side_effects_notice:"mock",
      evidence:args.network.trace?["127.0.0.1:1935","[::1]:1935"].flatMap(target=>
        (args.network.trace==="all"?["icmp","tcp","udp"]:[args.network.trace]).map(protocol=>({
      type:"route",engine:"NextTrace",protocol,target,status:"OK",reached:true,
      detail:"loopback",hops:[{ttl:1,addresses:["127.0.0.1"],nodes:{"127.0.0.1":{ptr:"<test>"}},
      received:4,sent:5,loss_pct:20,avg_ms:1,min_ms:0.5,max_ms:2,stddev_ms:0.3}]}))):[]}
    }}}""")
    page.goto(Path("ui/index.html").resolve().as_uri())
    assert page.locator("#stages>div").count()==6, errors
    assert page.get_attribute("#url","type")=="text"
    assert page.get_attribute("#streamKey","type")=="text"
    page.fill("#url","localhost")
    page.click("#run")
    page.wait_for_selector("#save:enabled")
    assert "链路通过 · 未执行推流" in page.inner_text("#status")
    assert not page.evaluate("calls[0].args.confirmed")
    assert page.evaluate("calls[0].args.url==='localhost' && calls[0].args.stream_key===null")
    assert page.input_value("#mode")=="auto"
    assert page.evaluate("calls[0].args.network.trace==='all' && calls[0].args.network.trace_index===0 && calls[0].args.network.mtr && calls[0].args.network.rdns && !calls[0].args.network.online_geo")
    assert page.locator("#routes button").count()==6
    page.locator("#routes button").last.click()
    assert "UDP" in page.inner_text("#pathSummary") and "[::1]" in page.inner_text("#pathSummary")
    page.select_option("#mode","original")
    page.click("#run")
    assert not page.is_visible("dialog")
    page.fill("#streamKey","room?sign=a%2Bb")
    page.click("#run")
    page.click("#cancel")
    assert page.evaluate("calls.length")==1
    page.click("#run")
    page.click("#confirm")
    page.wait_for_function("window.calls.length === 2")
    page.wait_for_selector("#save:enabled")
    assert page.evaluate("calls[1].args.confirmed && calls[1].args.original")
    assert page.evaluate("calls[1].args.stream_key==='room?sign=a%2Bb'")
    page.click("#save")
    assert page.evaluate("calls[2].name")=="export_report"
    assert page.is_visible("#path")
    page.select_option("#mode","safe")
    page.click("#network summary")
    page.select_option("#trace","tcp")
    page.check("#mtr")
    page.click("#run")
    page.wait_for_selector("#hops tr")
    assert page.evaluate("calls[3].args.network.mtr")
    assert "20.0%" in page.inner_text("#hops")
    assert "<test>" in page.inner_text("#hops")
    page.evaluate("window.failCheck=true")
    page.click("#run")
    page.wait_for_selector("#run:enabled")
    assert "WORKER_EXIT" in page.inner_text("#advice")
    page.click("#logPanel summary")
    page.wait_for_function("document.getElementById('logText').textContent === 'WORKER_EXIT'")
    assert page.inner_text("#logText")=="WORKER_EXIT"
    assert page.text_content("#proof pre") == ""
    page.evaluate("window.delayLogs=true")
    page.click("#refreshLogs")
    page.evaluate("window.delayLogs=false; window.failCheck=false; window.delayCheck=true")
    page.click("#run")
    page.wait_for_function("!!window.finishCheck")
    assert page.text_content("#logText") == "" and page.is_disabled("#refreshLogs")
    page.evaluate("window.delayCheck=false; window.finishCheck()")
    page.wait_for_selector("#save:enabled")
    page.wait_for_function("document.getElementById('logText').textContent === 'CHECK_RETURNED'")
    page.evaluate("window.oldLogs('STALE_LOG')")
    assert page.text_content("#logText") == "CHECK_RETURNED"
    page.select_option("#mode","auto")
    before = page.evaluate("calls.length")
    page.click("#run")
    assert page.is_visible("dialog") and "OBS" in page.inner_text("#risk")
    page.click("#cancel")
    assert page.evaluate("calls.length") == before
    assert page.text_content("#logText") == "CHECK_RETURNED"
    page.click("#run")
    page.click("#confirm")
    page.wait_for_selector("#save:enabled")
    assert page.evaluate("calls.at(-1).args.confirmed && calls.at(-1).args.original")
    assert page.evaluate("calls.at(-1).args.stream_key==='room?sign=a%2Bb'")
    assert page.input_value("#mode") == "auto"
    page.fill("#streamKey","")
    page.fill("#url","rtmp://localhost/live/room?sign=xyz")
    page.press("#url","Enter")
    page.click("#linkOnly")
    page.wait_for_selector("#save:enabled")
    assert page.evaluate("!calls.at(-1).args.confirmed && !calls.at(-1).args.original")
    page.click("#run")
    page.click("#confirm")
    page.wait_for_selector("#save:enabled")
    assert page.evaluate("calls.at(-1).args.confirmed && calls.at(-1).args.original")
    page.select_option("#mode","safe")
    page.select_option("#trace","")
    page.click("#run")
    page.wait_for_selector("#save:enabled")
    assert not page.is_visible("#path")
    assert page.evaluate("!calls.at(-1).args.confirmed && !calls.at(-1).args.original")
    page.select_option("#mode","test")
    assert not page.is_visible("#keyRow")
    assert page.is_visible("#test")
    for w in [720,1060]:
        page.set_viewport_size({"width":w,"height":700})
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
    page.click("#updates")
    page.wait_for_function("document.getElementById('updateTitle').textContent==='已是最新版本'")
    page.click("#later")
    page.evaluate("window.available={build:'123',tag:'v1.1.0-preview.12',size:1234567}")
    page.click("#updates")
    page.wait_for_selector("#upgrade")
    assert "preview.12" in page.inner_text("#updateTitle")
    page.click("#later")
    assert not page.is_visible("#updatePanel")
    page.click("#updates")
    page.click("#upgrade")
    page.wait_for_function("window.installed==='123'")
    assert "校验失败" in page.inner_text("#updateMessage")
    assert page.is_enabled("#run")
    # Exercise the complete tab flow while stubbing only Tauri's native commands.
    page.evaluate("""() => {
      const previous = window.__TAURI__.core.invoke
      window.batches=[]
      window.__TAURI__.core.invoke=async(name,args)=>{
        const request={origin:'https://example.test',method:'GET',path:'/profile',read_only:true}
        if(name==='preview_http'){
          if(args.input==='bad')throw '第 1 条命令格式错误'
          return [request,{...request,path:'/order',method:'POST',read_only:false},
            {...request,path:'/<private>',credentials:true}]
        }
        if(name==='cancel_http'){ window.stopTest('已停止'); return }
        if(name!=='run_http')return previous(name,args)
        batches.push(args)
        if(window.holdBatch)return new Promise((_,reject)=>window.stopTest=reject)
        const s={start_ms:1,elapsed_ms:34,headers_ms:30,protocol:'HTTP/2.0',status:200}
        return {serial:[s,null,s],parallel:[s,null,{...s,status:429}]}
      }
    }""")
    page.click("#httpTab")
    assert not page.is_visible("#rtmpPanel") and page.is_visible("#curls")
    page.fill("#curls","bad")
    page.wait_for_selector("#parseInfo.invalid")
    assert page.is_disabled("#startBatch")
    batch = "curl 'https://example.test/profile'\ncurl https://example.test/order -d x=1\ncurl 'https://example.test/private?token=secret'"
    page.fill("#curls",batch)
    page.wait_for_selector("#startBatch:enabled")
    assert page.locator("#batchRows tr").count()==3
    assert "默认跳过" in page.inner_text("#batchRows")
    assert "secret" not in page.inner_text("#batchReport")
    page.click("#startBatch")
    assert not page.is_checked("#includeWrites") and "4 次" in page.inner_text("#requestTotal")
    page.check("#includeWrites")
    assert "6 次" in page.inner_text("#requestTotal")
    page.click("#backBatch")
    assert page.evaluate("batches.length===0")
    page.click("#startBatch")
    assert not page.is_checked("#includeWrites")
    page.click("#sendBatch")
    page.wait_for_selector("#saveBatch:enabled")
    assert page.evaluate("!batches[0].writes && batches[0].concurrency===6")
    assert "1 条请求仅在并发轮异常" in page.inner_text("#batchTitle")
    assert "429" in page.inner_text("#batchAdvice") and "第 3 条" in page.inner_text("#batchAdvice")
    assert "已跳过" in page.inner_text("#batchRows") and page.locator("#batchRows svg").count()==2
    assert page.locator("#batchRows private").count()==0
    page.click("#saveBatch")
    assert page.evaluate("!calls.at(-1).args.data.includes('secret') && !calls.at(-1).args.data.includes('private')")
    assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
    page.evaluate("window.holdBatch=true")
    page.select_option("#httpProtocol","http1")
    page.fill("#parallelism","3")
    page.click("#startBatch")
    page.check("#includeWrites")
    page.click("#sendBatch")
    page.wait_for_selector("#stopBatch")
    assert page.evaluate("batches[1].writes && batches[1].http1 && batches[1].concurrency===3")
    page.click("#stopBatch")
    page.wait_for_selector("#startBatch:visible")
    assert "已停止" in page.inner_text("#batchStats")
    page.click("#clearBatch")
    assert not page.input_value("#curls") and not page.is_visible("#batchReport")
    page.press("#httpTab","ArrowLeft")
    assert page.is_visible("#rtmpPanel")
    assert not errors, errors
    browser.close()
