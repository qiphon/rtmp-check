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
      if(name==='cancel_check'){
        if(window.checkId!==args.id)throw 'STALE_CHECK'
        if(!window.cancelAttempts++)return false
        window.cancelCheck("CHECK_CANCELLED")
        return true
      }
      if(name==='check'&&window.holdCheck){
        window.checkId=args.id
        return new Promise((_,reject)=>window.cancelCheck=reject)
      }
      if(name==='check')args=args.request
      window.calls.push({name,args})
      if(name==='export_report')return
      if(window.failCheck)throw 'WORKER_EXIT'
      if(window.delayCheck)await new Promise(resolve=>window.finishCheck=resolve)
      if(args.stability)return {checks:[{},{},{status:"PASS"},{status:"PASS"}],overall:"PASS",
        confidence:"medium",warning_codes:[],suggestion:"mock",side_effects_notice:"mock",
        evidence:[{type:"publish",target:"127.0.0.1:1935",frames:900,bitrate_kbps:4021,
                   elapsed_ms:15000,max_write_ms:12,reconnects:1,dropped_frames:0}]}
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
    assert page.evaluate("calls[3].args.stream_key===null")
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
    assert page.is_visible("#keyRow") and page.is_visible("#test")
    assert not page.is_visible("#stability")
    page.fill("#url","rtmps://origin.test/live")
    page.fill("#test","rtmps://alternate.test/live/testroom?sign=private")
    page.click("#run")
    assert "无法判断" in page.inner_text("#risk")
    page.click("#cancel")
    page.fill("#streamKey","old-key")
    page.select_option("#mode","safe")
    page.fill("#url","rtmps://new-origin.test/live")
    page.select_option("#mode","stability")
    assert page.input_value("#streamKey")==""
    page.click("#run")
    assert not page.is_visible("dialog")
    assert "原推流码" in page.inner_text("#keyHint")
    page.select_option("#mode","test")
    page.fill("#streamKey","original-room")
    page.click("#run")
    assert "alternate.test" in page.inner_text("#risk") and "private" not in page.inner_text("#risk")
    page.click("#confirm")
    page.wait_for_selector("#save:enabled")
    assert page.evaluate("calls.at(-1).args.stream_key==='original-room' && !calls.at(-1).args.original")
    page.select_option("#mode","stability")
    assert page.is_visible("#stability") and not page.is_checked("#reconnect")
    assert page.input_value("#resolution")=="1280x720" and page.input_value("#fps")=="30"
    assert page.input_value("#bitrate")=="3000" and page.input_value("#duration")=="15"
    page.fill("#duration","61")
    page.click("#run")
    assert not page.is_visible("dialog")
    page.fill("#duration","15")
    page.select_option("#resolution","1920x1080")
    page.select_option("#fps","60")
    page.fill("#bitrate","4000")
    page.check("#reconnect")
    page.select_option("#ipFamily","ipv4")
    page.fill("#bindIp","::1")
    page.click("#run")
    assert not page.is_visible("dialog")
    page.fill("#bindIp","127.0.0.1")
    page.click("#auth summary")
    assert page.get_attribute("#password","type")=="password"
    page.fill("#username","demo")
    page.fill("#password","test-password")
    page.click("#run")
    risk=page.inner_text("#risk")
    assert all(item in risk for item in ["重连","15 秒","4000","Adobe","alternate.test"])
    assert "test-password" not in risk and "private" not in risk
    page.click("#linkOnly")
    page.wait_for_selector("#save:enabled")
    assert page.evaluate("""() => {
      const r=calls.at(-1).args
      return !r.confirmed && !r.stability && !r.reconnect && !r.username && !r.password && !r.stream_key
    }""")
    page.click("#run")
    page.click("#confirm")
    page.wait_for_selector("#publish")
    assert page.evaluate("""() => {
      const r=calls.at(-1).args
      return r.stability && r.confirmed && r.reconnect && r.push_duration===15 &&
        r.width===1920 && r.height===1080 && r.fps===60 && r.bitrate_kbps===4000 &&
        r.bind_ip==='127.0.0.1' && r.ip_family==='ipv4' && r.username==='demo' && r.password==='test-password'
    }""")
    assert "127.0.0.1:1935" in page.inner_text("#publish")
    assert page.locator("#metrics dd").all_text_contents()==["15000 ms","900","4021 kbps","12 ms","1","0"]
    page.evaluate("window.holdCheck=true; window.cancelAttempts=0")
    page.click("#run")
    page.click("#confirm")
    assert page.inner_text("#stopCheck")=="停止试推"
    assert "55 秒" in page.inner_text("#advice")
    page.click("#stopCheck")
    page.wait_for_selector("#run:enabled")
    assert page.inner_text("#status")=="已停止诊断"
    assert page.evaluate("cancelAttempts===2")
    assert page.is_disabled("#save") and not page.is_visible("#publish")
    page.evaluate("window.holdCheck=false")
    page.fill("#test","rtmps://another.test/live/example")
    assert not page.input_value("#username") and not page.input_value("#password")
    assert not page.is_checked("#reconnect")
    page.fill("#username","demo")
    page.fill("#password","test-password")
    page.select_option("#mode","test")
    assert not page.input_value("#username") and not page.input_value("#password")
    page.select_option("#mode","stability")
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
        if(window.slowBatch){
          const unsent={start_ms:null,elapsed_ms:null,error:'本轮超时，未发送'}
          return {serial:[s,null,s],parallel:[{...s,timed_out:true,error:'本轮超时，结果不确定'},null,unsent]}
        }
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
    page.evaluate("window.holdBatch=false; window.slowBatch=true")
    page.click("#startBatch")
    page.click("#sendBatch")
    page.wait_for_selector("#saveBatch:enabled")
    assert "对比不完整" in page.inner_text("#batchTitle")
    assert "并发成功 0/1，超时 1，未发送 1" in page.inner_text("#batchStats")
    assert "默认跳过 1" in page.inner_text("#batchStats")
    assert page.locator("#batchRows svg").count()==1
    assert "200 · 本轮超时" in page.inner_text("#batchRows")
    page.click("#clearBatch")
    assert not page.input_value("#curls") and not page.is_visible("#batchReport")
    page.press("#httpTab","ArrowLeft")
    assert page.is_visible("#rtmpPanel")
    assert not errors, errors
    browser.close()
