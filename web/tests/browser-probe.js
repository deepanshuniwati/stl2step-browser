async (page) => {
  await page.goto("http://127.0.0.1:8765/web/tests/probe.html");
  const result = page.locator("#result");
  await result.filter({hasText: /^(PROBE|Error|Traceback)/}).waitFor({timeout: 180_000});
  return await result.innerText();
}
