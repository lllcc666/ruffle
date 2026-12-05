"use strict";

const openButton = document.querySelector("#open-preview");
const statusText = document.querySelector("#status");
const stage = document.querySelector("#player-stage");
const licenses = document.querySelector("#license-list");
const licenseText = document.querySelector("#license-text");
let runtimeScript;

function loadRuntime() {
  if (!runtimeScript) {
    // Set the global configuration before the selfhosted script registers itself.
    window.RufflePlayer = {
      config: {
        publicPath: "/ruffle/",
        polyfills: false,
        autoplay: "on",
        allowScriptAccess: false,
        allowNetworking: "internal", // Retain same-origin local asset loads.
        openUrlMode: "deny",
      },
    };
    runtimeScript = new Promise((resolve, reject) => {
      const script = document.createElement("script");
      script.src = "/ruffle/ruffle.js";
      script.addEventListener("load", resolve, { once: true });
      script.addEventListener("error", () => {
        script.remove();
        reject(new Error("Embedded Ruffle script could not be loaded"));
      }, { once: true });
      document.head.append(script);
    }).catch((error) => {
      runtimeScript = undefined;
      throw error;
    });
  }
  return runtimeScript;
}

openButton.addEventListener("click", async () => {
  openButton.disabled = true;
  statusText.textContent = "正在初始化内置 Ruffle…";
  try {
    await loadRuntime();
    const source = window.RufflePlayer.newest?.();
    if (!source) {
      throw new Error("Embedded Ruffle API is unavailable");
    }

    const player = source.createPlayer();
    stage.replaceChildren(player);
    stage.hidden = false;
    let loaded = false;
    player.addEventListener("loadeddata", () => {
      loaded = true;
      statusText.textContent = "已加载本地 Client.swf。在线登录及联机不可用。";
    }, { once: true });
    await player.ruffle().load("/client/Client.swf");
    if (!loaded) {
      statusText.textContent = "正在读取本地 Client.swf。如加载失败，请查看预览区提示并检查本地客户端目录。";
    }
    openButton.textContent = "已打开预览";
  } catch {
    stage.replaceChildren();
    stage.hidden = true;
    statusText.textContent = "无法启动本地预览。请检查封装是否完整，以及是否已提供包含 Client.swf 的本地客户端目录。";
    openButton.disabled = false;
  }
});

licenses.addEventListener("toggle", async () => {
  if (!licenses.open || licenseText.hasChildNodes()) {
    return;
  }
  licenseText.textContent = "正在读取内嵌许可证…";
  const notices = [
    ["Ruffle — Apache-2.0", "/licenses/ruffle-apache.txt", false],
    ["Ruffle — MIT", "/licenses/ruffle-mit.txt", false],
    ["Microsoft WebView2 SDK — License", "/licenses/webview2-license.txt", true],
    ["Microsoft WebView2 SDK — Notices", "/licenses/webview2-notice.txt", true],
  ];
  const entries = await Promise.all(notices.map(async ([name, path, optional]) => {
    const section = document.createElement("section");
    const heading = document.createElement("h2");
    const body = document.createElement("pre");
    heading.textContent = name;
    try {
      const response = await fetch(path, { credentials: "omit", redirect: "error" });
      if (optional && response.status === 404) {
        return null;
      }
      if (!response.ok) {
        throw new Error("Embedded notice is unavailable");
      }
      body.textContent = await response.text();
    } catch {
      body.textContent = "无法读取此内嵌声明。";
    }
    section.append(heading, body);
    return section;
  }));
  licenseText.replaceChildren(...entries.filter(Boolean));
});
