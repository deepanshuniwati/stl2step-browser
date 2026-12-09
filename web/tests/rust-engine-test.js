const worker = new Worker("../rust-worker.js", {type: "module"});
const result = document.querySelector("#result");
const download = document.querySelector("#download");
worker.onmessage = ({data}) => {
  if (data.type === "error") {
    result.textContent = "ERROR " + data.message;
    return;
  }
  window.rustReport = data.report;
  result.textContent = data.report;
  const url = URL.createObjectURL(new Blob([data.step], {type: "model/step"}));
  download.href = url;
  download.download = (new URLSearchParams(location.search).get("name") || "rust") + ".step";
  download.hidden = false;
};
worker.onerror = ({message}) => { result.textContent = "WORKER ERROR " + message; };
const file = new URLSearchParams(location.search).get("file");
const response = await fetch(file);
if (!response.ok) throw new Error("STL fetch failed: " + response.status);
const bytes = new Uint8Array(await response.arrayBuffer());
worker.postMessage({bytes}, [bytes.buffer]);
