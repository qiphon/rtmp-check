"""Run with Playwright and system Chromium. Stub only the native IPC boundary."""
from pathlib import Path
from playwright.sync_api import sync_playwright
with sync_playwright() as p:
    browser = p.chromium.launch(channel="chrome")
    page = browser.new_page(viewport={"width": 1060, "height": 790})
    errors = []
    page.on("pageerror",lambda e:errors.append(str(e)))
    page.add_init_script("""window.calls=[];
    window.__TAURI__={core:{invoke: async (name,args)=>{
      if(name==='logs')return 'WORKER_EXIT'
      if(name==='ui_error')return
      if(name==='check')args=args.request
      window.calls.push({name,args})
      if(name==='export_report')return
      if(window.failCheck)throw 'WORKER_EXIT' 
      return {checks:[],overall:"INCONCLUSIVE",confidence:"low",warning_codes:[],
      suggestion:"mock",side_effects_notice:"mock",
      evidence:args.network.trace?[{type:"route",engine:"NextTrace",protocol:"tcp",target:"127.0.0.1:1935",
      detail:"loopback",hops:[{ttl:1,addresses:["127.0.0.1"],nodes:{"127.0.0.1":{ptr:"<test>"}},
      received:4,sent:5,loss_pct:20,avg_ms:1,min_ms:0.5,max_ms:2,stddev_ms:0.3}]}]:[]}
    }}}""")
    page.goto(Path("ui/index.html").resolve().as_uri())
    assert page.locator("#stages>div").count()==6, errors
    assert page.get_attribute("#url","type")=="text"
    assert page.get_attribute("#streamKey","type")=="text"
    page.fill("#url","localhost")
    page.click("#run")
    page.wait_for_selector("#save:enabled")
    assert not page.evaluate("calls[0].args.confirmed")
    assert page.evaluate("calls[0].args.url==='localhost' && calls[0].args.stream_key===null")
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
    assert not page.is_visible("#path")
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
    page.evaluate("window.failCheck=false")
    page.click("#run")
    page.wait_for_selector("#save:enabled")
    page.select_option("#mode","test")
    assert page.is_visible("#test")
    for w in [720,1060]:
        page.set_viewport_size({"width":w,"height":700})
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
    assert not errors, errors
    browser.close()
