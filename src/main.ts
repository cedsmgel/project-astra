import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

interface TabInfo {
  id: string;
  url: string;
  title: string;
}

const tabs: TabInfo[] = [];
let activeTabId: string | null = null;

const tabsStripEl = document.getElementById("tabs-strip") as HTMLDivElement;
const addressFormEl = document.getElementById("address-form") as HTMLFormElement;
const addressInputEl = document.getElementById("address-input") as HTMLInputElement;

const btnClose = document.getElementById("btn-close") as HTMLButtonElement;
const btnMinimize = document.getElementById("btn-minimize") as HTMLButtonElement;
const btnMaximize = document.getElementById("btn-maximize") as HTMLButtonElement;

const btnBack = document.getElementById("btn-back") as HTMLButtonElement;
const btnForward = document.getElementById("btn-forward") as HTMLButtonElement;
const btnReload = document.getElementById("btn-reload") as HTMLButtonElement;
const btnNewTab = document.getElementById("btn-new-tab") as HTMLButtonElement;

const appWindow = getCurrentWindow();

function renderTabs(): void {
  tabsStripEl.innerHTML = "";

  for (const tab of tabs) {
    const tabEl = document.createElement("div");
    tabEl.className = `tab-item${tab.id === activeTabId ? " active" : ""}`;
    tabEl.role = "tab";
    tabEl.setAttribute("aria-selected", String(tab.id === activeTabId));
    tabEl.title = tab.url;

    const titleEl = document.createElement("span");
    titleEl.className = "tab-title";
    titleEl.textContent = tab.title || "New Tab";

    const closeBtn = document.createElement("button");
    closeBtn.className = "tab-close";
    closeBtn.type = "button";
    closeBtn.textContent = "×";
    closeBtn.title = "Close tab";
    closeBtn.setAttribute("aria-label", `Close ${tab.title}`);

    closeBtn.addEventListener("click", (event) => {
      event.stopPropagation();
      void handleCloseTab(tab.id);
    });

    tabEl.addEventListener("click", () => {
      if (tab.id !== activeTabId) {
        void handleSwitchTab(tab.id);
      }
    });

    tabEl.appendChild(titleEl);
    tabEl.appendChild(closeBtn);
    tabsStripEl.appendChild(tabEl);
  }
}

function syncAddressBar(): void {
  const current = tabs.find((t) => t.id === activeTabId);
  if (document.activeElement !== addressInputEl) {
    addressInputEl.value = current ? current.url : "";
  }
}

async function syncMaximizeIcon(): Promise<void> {
  const maximized = await appWindow.isMaximized();
  btnMaximize.title = maximized ? "Restore" : "Maximize";
  btnMaximize.setAttribute("aria-label", maximized ? "Restore window" : "Maximize window");
  btnMaximize.innerHTML = maximized
    ? '<svg viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M3.5 3.5V1.5h7v7h-2" stroke="currentColor" stroke-width="1.1"/><rect x="1.5" y="3.5" width="7" height="7" stroke="currentColor" stroke-width="1.1"/></svg>'
    : '<svg viewBox="0 0 12 12" fill="none" aria-hidden="true"><rect x="1.5" y="1.5" width="9" height="9" stroke="currentColor" stroke-width="1.1"/></svg>';
}

async function handleCreateTab(url?: string): Promise<void> {
  const created = await invoke<TabInfo>("create_tab", { url: url ?? null });
  tabs.push(created);
  activeTabId = created.id;
  renderTabs();
  syncAddressBar();
}

async function handleSwitchTab(tabId: string): Promise<void> {
  const info = await invoke<TabInfo>("switch_tab", { tabId });
  const existing = tabs.find((t) => t.id === info.id);
  if (existing) {
    existing.url = info.url;
    existing.title = info.title;
  }
  activeTabId = info.id;
  renderTabs();
  syncAddressBar();
}

async function handleCloseTab(tabId: string): Promise<void> {
  const nextActiveId = await invoke<string | null>("close_tab", { tabId });
  const idx = tabs.findIndex((t) => t.id === tabId);
  if (idx !== -1) {
    tabs.splice(idx, 1);
  }

  if (tabs.length === 0) {
    activeTabId = null;
    renderTabs();
    syncAddressBar();
    return;
  }

  activeTabId = nextActiveId ?? tabs[tabs.length - 1].id;
  renderTabs();
  syncAddressBar();
}

async function handleNavigate(input: string): Promise<void> {
  if (tabs.length === 0 || !activeTabId) {
    await handleCreateTab(input);
    addressInputEl.blur();
    syncAddressBar();
    return;
  }
  const updated = await invoke<TabInfo>("navigate_to", { input });
  const target = tabs.find((t) => t.id === updated.id);
  if (target) {
    target.url = updated.url;
    target.title = updated.title;
  }
  renderTabs();
  addressInputEl.blur();
  syncAddressBar();
}

btnClose.addEventListener("click", () => {
  void appWindow.close();
});

btnMinimize.addEventListener("click", () => {
  void appWindow.minimize();
});

btnMaximize.addEventListener("click", async () => {
  await appWindow.toggleMaximize();
  await syncMaximizeIcon();
});

btnBack.addEventListener("click", () => {
  void invoke("go_back");
});

btnForward.addEventListener("click", () => {
  void invoke("go_forward");
});

btnReload.addEventListener("click", () => {
  void invoke("reload_tab");
});

btnNewTab.addEventListener("click", () => {
  void handleCreateTab();
});

addressFormEl.addEventListener("submit", (event) => {
  event.preventDefault();
  const value = addressInputEl.value.trim();
  if (value) {
    void handleNavigate(value);
  }
});

addressInputEl.addEventListener("focus", () => {
  addressInputEl.select();
});

function cycleTab(direction: 1 | -1): void {
  if (tabs.length <= 1 || !activeTabId) return;
  const idx = tabs.findIndex((t) => t.id === activeTabId);
  if (idx === -1) return;
  const nextIdx = (idx + direction + tabs.length) % tabs.length;
  void handleSwitchTab(tabs[nextIdx].id);
}

function handleShortcut(cmd: string): void {
  switch (cmd) {
    case "new-tab":
      void handleCreateTab();
      break;
    case "close-tab":
      if (activeTabId) {
        void handleCloseTab(activeTabId);
      }
      break;
    case "focus-address-bar":
      addressInputEl.focus();
      addressInputEl.select();
      break;
    case "reload-tab":
      void invoke("reload_tab");
      break;
    case "next-tab":
      cycleTab(1);
      break;
    case "prev-tab":
      cycleTab(-1);
      break;
  }
}

window.addEventListener("keydown", (event) => {
  const key = event.key.toLowerCase();
  if (event.ctrlKey && !event.altKey && key === "t") {
    event.preventDefault();
    handleShortcut("new-tab");
  } else if (event.ctrlKey && !event.altKey && key === "w") {
    event.preventDefault();
    handleShortcut("close-tab");
  } else if (event.ctrlKey && !event.altKey && key === "l") {
    event.preventDefault();
    handleShortcut("focus-address-bar");
  } else if ((event.ctrlKey && !event.altKey && key === "r") || event.key === "F5") {
    event.preventDefault();
    handleShortcut("reload-tab");
  } else if (event.ctrlKey && event.key === "Tab") {
    event.preventDefault();
    handleShortcut(event.shiftKey ? "prev-tab" : "next-tab");
  } else if (event.altKey && !event.ctrlKey && event.key === "ArrowLeft") {
    event.preventDefault();
    void invoke("go_back");
  } else if (event.altKey && !event.ctrlKey && event.key === "ArrowRight") {
    event.preventDefault();
    void invoke("go_forward");
  } else if (event.key === "Escape" && document.activeElement === addressInputEl) {
    event.preventDefault();
    addressInputEl.blur();
    syncAddressBar();
  }
});

async function bootstrap(): Promise<void> {
  await listen<TabInfo>("tab-updated", (event) => {
    const payload = event.payload;
    const target = tabs.find((t) => t.id === payload.id);
    if (target) {
      target.url = payload.url;
      target.title = payload.title;
      renderTabs();
      if (payload.id === activeTabId) {
        syncAddressBar();
      }
    }
  });

  await listen<string>("open-url-in-new-tab", (event) => {
    if (event.payload) {
      void handleCreateTab(event.payload);
    }
  });

  await listen<string>("shortcut-triggered", (event) => {
    handleShortcut(event.payload);
  });

  await appWindow.onResized(() => {
    void syncMaximizeIcon();
  });

  await syncMaximizeIcon();
  await handleCreateTab("https://www.google.com");
}

void bootstrap();
