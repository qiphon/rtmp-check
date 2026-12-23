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
      window.calls.push({name,args})
      return {checks:[],overall:"INCONCLUSIVE",confidence:"low",warning_codes:[],
      suggestion:"mock",side_effects_notice:"mock"}
    }}}""")
    page.goto(Path("ui/index.html").resolve().as_uri())
    assert page.locator("#stages>div").count()==6, errors
    page.fill("#url","rtmp://localhost/live/test")
    page.click("#run")
    page.wait_for_selector("#save:enabled")
    assert not page.evaluate("calls[0].args.confirmed")
    page.select_option("#mode","original")
    page.click("#run")
    page.click("#cancel")
    assert page.evaluate("calls.length")==1
    page.click("#run")
    page.click("#confirm")
    page.wait_for_function("window.calls.length === 2")
    page.wait_for_selector("#save:enabled")
    assert page.evaluate("calls[1].args.confirmed && calls[1].args.original")
    page.click("#save")
    assert page.evaluate("calls[2].name")=="export_report"
    page.select_option("#mode","test")
    assert page.is_visible("#test")
    for w in [720,1060]:
        page.set_viewport_size({"width":w,"height":700})
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
    assert not errors, errors
    browser.close()
