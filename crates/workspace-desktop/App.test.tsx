import { expect, open, test } from "nsh/test";

const editor = "id:markdown-editor";
const title = "id:note-title";
const zoomValue = (value: number) => `text:${value}%`;
const status = (texts: string[], value: string) => texts.some((text) => text.includes(value));
const content = "# 新笔记\n\n中文实时预览\n\n| 列名 |\n| --- |\n| 内容 |\n\n~~已删除~~\n\n```rust\nlet value = 1;\n```\n\n```mermaid\nflowchart LR\n  A[Start] --> B[Done]\n```\n\n~~~mermaid\nsequenceDiagram\n  Alice->>Bob: Hello\n~~~\n\n```mermaid\ninvalid diagram\n```\n\n![封面](https://example.com/cover.png)\n";

test("assistant collapses to the right edge and restores its width and draft across tabs", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  const composer = "id:assistant-composer";
  const field = "id:assistant-input";
  const assistant = "id:assistant-panel";
  const toggle = "id:assistant-toggle";
  const handle = "role:adjustable[调整工作区和助手的宽度]";
  const bottom = () => {
    const frame = app.layout(composer)!;
    return frame.y + frame.height - app.layout("id:workspace-status")!.y;
  };
  const start = bottom();
  const width = () => app.layout(assistant)!.width;
  const initialWidth = width();
  expect(app.enabled("id:assistant-send")).toBe(false);
  await app.waitFor(handle);
  await app.drag(handle, { x: -64, y: 0 });
  await app.waitUntil(() => width() > initialWidth + 40);
  const draggedWidth = width();
  expect(Math.abs(bottom() - start)).toBeLessThan(2);
  await app.keyboard.press("alt+shift+right");
  await app.waitUntil(() => width() < draggedWidth - 20);
  expect(Math.abs(bottom() - start)).toBeLessThan(2);
  await app.type(field, "只保留在聊天框");
  expect(app.enabled("id:assistant-send")).toBe(true);
  const resizedWidth = width();
  const editorWidth = app.layout(editor)!.width;
  await app.press(toggle);
  await app.waitUntil(() => !app.shows(assistant) && !app.shows(handle));
  const arrow = app.layout(toggle)!;
  const frame = app.layout("id:workspace-status")!;
  expect(Math.abs(arrow.x + arrow.width - frame.x - frame.width)).toBeLessThan(2);
  expect(app.layout(editor)!.width).toBeGreaterThan(editorWidth + 200);
  await app.keyboard.press("alt+2");
  await app.waitFor("id:browser-address");
  expect(app.shows(assistant)).toBe(false);
  await app.press(toggle);
  await app.waitFor(field);
  await app.waitUntil(() => Math.abs(width() - resizedWidth) < 2);
  expect(app.value(field)).toBe("只保留在聊天框");
  await app.keyboard.press("alt+1");
  await app.waitFor(editor);
  expect(app.value(field)).toBe("只保留在聊天框");
  expect(app.value(editor)?.startsWith("# 中文笔记")).toBe(true);
});

test("the assistant waits for its exit and reopening during it keeps the draft", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: false, clock: {} });
  const clock = app.clock!;
  const toggle = "id:assistant-toggle";
  const field = "id:assistant-input";
  await app.type(field, "保留这条草稿");
  await app.press(toggle);
  expect(app.accessibility(toggle)?.label).toBe("展开助手");
  await clock.runFor(40);
  await app.press(toggle);
  await clock.runFor(350);
  expect(app.accessibility(toggle)?.label).toBe("收起助手");
  expect(app.value(field)).toBe("保留这条草稿");

  const editorWidth = () => app.layout(editor)!.width;
  const splitWidth = editorWidth();
  await app.press(toggle);
  await clock.runFor(40);
  expect(Math.abs(editorWidth() - splitWidth)).toBeLessThan(2);
  await clock.runFor(310);
  expect(app.shows(field)).toBe(false);
  expect(editorWidth()).toBeGreaterThan(splitWidth + 200);

  await app.press(toggle);
  await clock.runFor(180);
  expect(Math.abs(editorWidth() - splitWidth)).toBeLessThan(2);
  expect(app.value(field)).toBe("保留这条草稿");
});

test("selected editor text can be appended from its context menu", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  await app.clear(editor);
  await app.type(editor, "一段文字🙂");
  await app.rightClick(editor);
  await app.press("id:select-all-text");
  await app.rightClick(editor);
  await app.waitFor("id:selection-to-note");
  await app.press("id:selection-to-note");
  expect(app.value(editor)).toBe("一段文字🙂\n\n> 一段文字🙂");
});

test("short conversations start at the top and append each turn below the last", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux", reducedMotion: true });
  const send = "id:assistant-send";
  const thread = "id:assistant-thread";
  for (let i = 0; i < 5; i++) await app.keyboard.press("ctrl+=");
  await app.waitFor(zoomValue(150));
  for (const prompt of ["第一条聊天消息", "第二条聊天消息"]) {
    await app.type("id:assistant-input", prompt);
    await app.press(send);
    await app.waitFor(`text:${prompt}`);
    await app.waitUntil(() => !app.enabled(send));
  }
  const first = app.layout("text:第一条聊天消息")!;
  const second = app.layout("text:第二条聊天消息")!;
  const threadTop = app.layout(thread)!.y;
  expect(first.y).toBeGreaterThanOrEqual(threadTop);
  expect(first.y - threadTop).toBeLessThan(24);
  expect(second.y).toBeGreaterThan(first.y + first.height);
  expect(second.y - first.y - first.height).toBeLessThan(72);
  expect(app.texts()).not.toContain("GPT-6.2 Sol");
});

test("assistant draft grows to six lines and expands, collapses, and resets", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux", reducedMotion: true });
  const field = "id:assistant-input";
  const panel = "id:assistant-panel";
  const composer = "id:assistant-composer";
  const handle = "id:assistant-resize-composer";
  const height = () => app.layout(field)!.height;
  const bottom = () => app.layout(composer)!.y + app.layout(composer)!.height;
  const initial = height();
  const composerBottom = bottom();
  const near = (a: number, b: number) => Math.abs(a - b) < 2;

  await app.type(field, "one\ntwo");
  expect(near(height(), initial)).toBe(true);
  await app.type(field, "\nthree");
  await app.waitUntil(() => near(height(), initial + 20));
  await app.type(field, "\nfour\nfive\nsix");
  await app.waitUntil(() => near(height(), initial + 80));
  expect(app.shows(handle)).toBe(false);
  await app.type(field, "\nseven");
  await app.waitFor("role:button[展开消息输入框]");
  expect(near(height(), initial + 80)).toBe(true);

  await app.press(handle);
  await app.waitFor("role:button[收起消息输入框]");
  await app.waitUntil(() => near(app.layout(composer)!.y - app.layout(panel)!.y, 40));
  expect(height()).toBeGreaterThan(initial + 80);
  expect(near(bottom(), composerBottom)).toBe(true);
  expect(app.value(field)).toBe("one\ntwo\nthree\nfour\nfive\nsix\nseven");
  await app.press(handle);
  await app.waitUntil(() => near(height(), initial + 80));

  await app.clear(field);
  await app.waitUntil(() => !app.shows(handle) && near(height(), initial));
  await app.paste(field, { text: "wrapped words ".repeat(75) });
  await app.waitFor("role:button[展开消息输入框]");
  await app.press(handle);
  await app.waitFor("role:button[收起消息输入框]");
  await app.clear(field);
  await app.waitUntil(() => !app.shows(handle) && near(height(), initial));
});

test("assistant keeps three blank lines above the composer when the transcript fills", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux", reducedMotion: true });
  const field = "id:assistant-input";
  const send = "id:assistant-send";
  const handle = "id:assistant-resize-composer";
  const initial = app.layout(field)!.height;
  const tallPrompt = Array.from({ length: 40 }, (_, index) => `聊天内容 ${index}`).join("\n");
  await app.paste(field, { text: tallPrompt });
  await app.waitFor(handle);
  await app.press(handle);
  await app.waitFor("role:button[收起消息输入框]");
  await app.press(send);
  await app.waitUntil(() => !app.shows(handle) && Math.abs(app.layout(field)!.height - initial) < 2);
  await app.waitUntil(() => !app.enabled(send));

  const lastPrompt = "最后一条聊天消息";
  await app.type(field, lastPrompt);
  await app.press(send);
  await app.waitFor(`text:${lastPrompt}`);
  await app.waitUntil(() => {
    const thread = app.layout("id:assistant-thread")!;
    const message = app.layout(`text:${lastPrompt}`);
    return message != null && message.y >= thread.y && message.y + message.height <= thread.y + thread.height + 1;
  });
  const thread = app.layout("id:assistant-thread")!;
  const composer = app.layout("id:assistant-composer")!;
  expect(composer.y - thread.y - thread.height).toBeGreaterThanOrEqual(59);
});

test("image generation opens all six ratios without sending", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  await app.type("id:assistant-input", "一只猫");
  await app.press("id:assistant-generate-image");
  for (const ratio of ["4-3", "16-9", "16-10", "3-4", "9-16", "10-16"]) {
    await app.waitFor("id:assistant-image-ratio-" + ratio);
  }
  expect(app.value("id:assistant-input")).toBe("一只猫");
  expect(app.shows("id:assistant-question")).toBe(false);
});

test("notes enlarge a small embedded PNG without cropping it", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  await app.clear(editor);
  // A 48×192 portrait, like an image downsized to stay within the note size limit.
  const portrait = "iVBORw0KGgoAAAANSUhEUgAAADAAAADAAQAAAABq690zAAAAGUlEQVR42mP4DwYMo9QQpUbB0AajSXhIUwCa6P0f2OUzEwAAAABJRU5ErkJggg==";
  await app.type(editor, `![图](data:image/png;base64,${portrait})`);
  await app.press("id:tab-notes");
  await app.press("id:note-render");
  await app.waitFor("id:note-inline-png");
  const image = app.layout("id:note-inline-png")!;
  const preview = app.layout("id:markdown-document")!;
  expect(image.width).toBeGreaterThan(48 * 2);
  expect(image.width).toBeLessThanOrEqual(preview.width);
  expect(image.height).toBeLessThanOrEqual(app.window("main").state()!.contentBounds.size.height);
  expect(Math.abs(image.height / image.width - 4)).toBeLessThan(0.05);
});

test("notes render on demand and return to the unchanged Markdown source", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux", reducedMotion: true });
  expect(app.value(editor)?.startsWith("# 中文笔记\n\n")).toBe(true);
  expect(app.shows("id:markdown-document")).toBe(false);
  await app.clear(editor);
  await app.type(editor, content);
  expect(app.shows("id:markdown-document")).toBe(false);
  await app.press("id:tab-notes");
  await app.waitFor("id:note-save-pdf");
  await app.press("id:note-render");
  await app.waitFor("id:markdown-document >> text:列名");
  await app.waitFor("id:markdown-document >> text:中文实时预览");
  await app.waitFor("text:let value = 1;");
  await app.waitUntil(() => app.count("id:mermaid-diagram") === 2);
  await app.waitFor("无法渲染 Mermaid 图表，请检查源码。");
  await app.waitFor("invalid diagram");
  await app.waitFor("[需连接隧道才能加载外链图片]");
  expect(app.shows("id:note-remote-image")).toBe(false);
  expect(app.shows(editor)).toBe(false);
  await app.press("id:tab-notes");
  await app.waitFor("text:返回编辑原文");
  await app.press("id:note-render");
  expect(app.shows("id:markdown-document")).toBe(false);
  expect(app.value(editor)).toBe(content);
});

test("the preview scales ordinary Markdown text with the interface", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  const line = "id:markdown-document >> text:测试字号";
  await app.clear(editor);
  await app.type(editor, "测试字号");
  await app.press("id:tab-notes");
  await app.press("id:note-render");
  await app.waitFor(line);
  const initial = app.layout(line)!.height;
  for (let i = 0; i < 10; i++) await app.keyboard.press("ctrl+=");
  await app.waitFor(zoomValue(200));
  expect(app.layout(line)!.height).toBeGreaterThan(initial * 1.8);
});

test("long drafts remain editable with reduced motion in a small dark window", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", colorScheme: "dark", reducedMotion: true });
  const draft = "中文长段落与换行\n\n".repeat(80);
  await app.clear(editor);
  await app.type(editor, draft);
  expect(app.value(editor)).toBe(draft);
  await app.clear(editor);
  await app.type(editor, "长文后继续编辑");
  expect(app.value(editor)).toBe("长文后继续编辑");
});

test("the zoom popup keeps the header in place and increases upward from 50 to 200 percent", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  const trigger = "id:workspace-zoom";
  const thumb = "role:adjustable[窗口缩放百分比]";
  await app.waitFor(zoomValue(100));
  expect(app.shows(thumb)).toBe(false);
  const triggerFrame = app.layout(trigger)!;
  const titleY = app.layout(title)!.y;
  await app.press(trigger);
  await app.waitFor(thumb);
  expect(app.layout(title)!.y).toBe(titleY);
  expect(app.layout(thumb)!.y).toBeGreaterThan(triggerFrame.y + triggerFrame.height);
  await app.keyboard.press("up");
  await app.waitFor(zoomValue(110));
  await app.keyboard.press("down");
  await app.waitFor(zoomValue(100));
  await app.drag(thumb, { x: 0, y: 55 });
  await app.waitFor(zoomValue(50));
  await app.drag(thumb, { x: 0, y: -150 });
  await app.waitFor(zoomValue(200));
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows(thumb));
});

test("the signed-out account icon opens Dashboard and GitHub login in header order", async () => {
  const app = await open(".", { platform: "linux", reducedMotion: true });
  const account = "id:account-menu";
  const dashboard = "id:account-dashboard";
  await app.waitUntil(() => status(app.texts(), "未登录"));
  expect(app.layout(account)!.x).toBeLessThan(app.layout("id:workspace-zoom")!.x);
  expect(app.layout("id:workspace-zoom")!.x).toBeLessThan(app.layout("id:appearance-toggle")!.x);
  expect(app.shows(dashboard)).toBe(false);
  await app.press(account);
  await app.waitFor(dashboard);
  expect(app.enabled(dashboard)).toBe(false);
  await app.waitFor("text:使用 GitHub 登录");
  expect(app.enabled("id:account-action")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows(dashboard));
});

test("the appearance button switches directly between light and dark", async () => {
  const app = await open(".", { platform: "linux", colorScheme: "dark", reducedMotion: true });
  const light = "role:button[切换浅色]";
  const dark = "role:button[切换深色]";
  await app.press(light);
  await app.waitFor(dark);
  await app.press(dark);
  await app.waitFor(light);
  expect(app.texts()).not.toContain("跟随系统");
});

test("workspace search finds draft text and assistant turns and can reopen the pane", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux", reducedMotion: true });
  const search = "id:workspace-search";
  const field = "id:workspace-search-input";
  await app.type(editor, "桌面搜索词在笔记正文");
  await app.type("id:assistant-input", "桌面搜索词在助手历史");
  await app.press("id:assistant-send");
  await app.waitFor("id:assistant-question");
  await app.press("id:assistant-toggle");
  await app.press("id:tab-browser");
  await app.press(search);
  await app.waitFor(field);
  await app.type(field, "桌面搜索词");
  await app.keyboard.press("enter");
  await app.waitFor("id:workspace-search-current-note");
  await app.waitFor("id:workspace-search-chat-result");
  await app.press("id:workspace-search-chat-result");
  await app.waitFor("id:assistant-question");
  await app.press(search);
  await app.type(field, "桌面搜索词");
  await app.press("id:workspace-search-submit");
  await app.press("id:workspace-search-current-note");
  await app.waitFor(editor);
  expect(app.value(editor)?.includes("桌面搜索词在笔记正文")).toBe(true);
  await app.press(search);
  await app.type(field, "没有这串字");
  await app.keyboard.press("enter");
  await app.waitFor("没有匹配的笔记");
  await app.waitFor("没有匹配的助手对话");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows(field));
});

test("centered tabs switch pages on the first press and open the menu on the second", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux" });
  await app.waitUntil(() => status(app.texts(), "草稿仅保留在此窗口"));
  const notes = app.layout("id:tab-notes")!;
  const browse = app.layout("id:tab-browser")!;
  const width = app.layout("id:workspace-status")!.width;
  expect(Math.abs((notes.x + browse.x + browse.width - width) / 2)).toBeLessThan(2);
  await app.press("id:tab-notes");
  await app.waitFor("id:note-save-as");
  expect(app.enabled("id:note-save-as")).toBe(false);
  await app.keyboard.press("escape");
  await app.clear(editor);
  await app.type(editor, "尚未保存的笔记");
  await app.waitUntil(() => status(app.texts(), "有未保存的修改"));
  await app.press("id:tab-browser");
  await app.waitFor("id:workspace-context");
  expect(status(app.texts(), "有未保存的修改")).toBe(false);
  expect(app.shows("id:Google")).toBe(false);
  await app.press("id:tab-browser");
  await app.waitFor("id:Google");
  expect(app.shows("id:Facebook")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("id:Google"));
  await app.press("id:tab-notes");
  expect(app.shows("id:note-render")).toBe(false);
  await app.waitUntil(() => status(app.texts(), "有未保存的修改"));
  expect(app.value(editor)).toBe("尚未保存的笔记");
  await app.keyboard.press("alt+2");
  await app.waitFor("id:browser-address");
  expect(app.shows("id:Google")).toBe(false);
  await app.keyboard.press("alt+1");
  await app.waitFor(editor);
});

test("Servo browsing requires opting into local network while signed out", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  const tab = "id:tab-browser";
  const item = "id:browser-network";
  const address = "id:browser-address";
  const openPage = "id:browser-open";
  const cloudUnavailable = "Servo 云端网络暂不可用。可在「浏览」菜单切换到本机网络。 · 未登录";
  await app.press(tab);
  await app.waitFor(cloudUnavailable);
  expect(app.enabled(openPage)).toBe(false);
  await app.type(address, "example.test");
  await app.keyboard.press("enter");
  expect(app.value(address)).toBe("example.test");
  await app.press(tab);
  await app.waitFor("label:使用本机网络浏览");
  expect(app.layout(item)!.y).toBeLessThan(app.layout("id:Google")!.y);
  expect(app.enabled("id:Google")).toBe(false);
  await app.press(item);
  await app.waitFor("正在使用本机网络 · 未登录");
  expect(app.enabled(openPage)).toBe(true);
  expect(app.enabled("id:browser-reload")).toBe(false);
  expect(app.shows(item)).toBe(false);

  await app.press(tab);
  await app.waitFor("label:使用云端网络浏览");
  expect(app.enabled("id:Google")).toBe(true);
  await app.keyboard.press("home");
  await app.keyboard.press("enter");
  await app.waitFor(cloudUnavailable);
  expect(app.enabled(openPage)).toBe(false);
  expect(app.shows(item)).toBe(false);
  expect(app.openedUrls()).toEqual([]);
});

test("the default browser opens a valid address only in local mode", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", reducedMotion: true });
  const tab = "id:tab-browser";
  const address = "id:browser-address";
  const item = "id:browser-open-external";
  await app.press(tab);
  await app.type(address, "example.test/watch?v=1");
  await app.press(tab);
  expect(app.enabled(item)).toBe(false);
  await app.press("id:browser-network");
  await app.press(tab);
  await app.waitFor("label:在默认浏览器打开");
  await app.keyboard.press("home");
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  expect(app.openedUrls()).toEqual(["https://example.test/watch?v=1"]);
  await app.clear(address);
  await app.type(address, "file:///example.txt");
  await app.press(tab);
  expect(app.enabled(item)).toBe(false);
});

test("the title can be clicked and edited after switching back to notes", async () => {
  const app = await open(".", { platform: "linux", reducedMotion: true });
  await app.waitUntil(() => status(app.texts(), "草稿仅保留在此窗口 · 未登录"));
  await app.type(title, "会议记录🙂");
  await app.waitUntil(() => status(app.texts(), "有未保存的修改"));
  await app.press("id:tab-browser");
  expect(app.shows(title)).toBe(false);
  await app.type("id:browser-address", "example.test");
  await app.press("id:tab-notes");
  expect(app.value(title)).toBe("会议记录🙂");
  await app.type(title, "x");
  const renamed = app.value(title);
  expect(renamed?.includes("x")).toBe(true);
  expect(renamed?.replace("x", "")).toBe("会议记录🙂");
  expect(app.value(editor)?.startsWith("# 中文笔记")).toBe(true);
  app.onDialog(() => "继续编辑");
  await app.window("main").pressClose();
  expect(app.value(title)).toBe(renamed);
});

test("arrow navigation switches tabs and Enter opens the selected menu", async () => {
  const app = await open(".", { platform: "linux", reducedMotion: true });
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  await app.keyboard.press("enter");
  await app.waitFor("id:note-render");
  await app.keyboard.press("escape");
  await app.keyboard.press("right");
  await app.waitFor("id:browser-address");
  expect(app.shows("id:Google")).toBe(false);
  await app.keyboard.press("enter");
  await app.waitFor("id:Google");
});

test("cancelling a notes window close keeps the draft editable", async () => {
  const app = await open(".", { platform: "linux" });
  await app.clear(editor);
  await app.type(editor, "尚未保存的笔记");
  app.onDialog(() => "继续编辑");
  await app.window("main").pressClose();
  expect(app.value(editor)).toBe("尚未保存的笔记");
  await app.press("id:tab-notes");
  expect(app.enabled("id:note-save")).toBe(true);
});

test("deleting a draft requires confirmation and clears the editor", async () => {
  const app = await open(".", { platform: "linux", reducedMotion: true });
  await app.waitUntil(() => status(app.texts(), "草稿仅保留在此窗口 · 未登录"));
  await app.press("id:tab-notes");
  await app.waitFor("id:note-delete");
  expect(app.enabled("id:note-delete")).toBe(false);
  await app.keyboard.press("escape");
  await app.type(editor, "保留，直到确认删除");
  const original = app.value(editor);
  await app.press("id:tab-notes");
  app.onDialog(() => "取消");
  await app.press("id:note-delete");
  expect(app.value(editor)).toBe(original);
  await app.press("id:tab-notes");
  app.onDialog(() => "删除笔记");
  await app.press("id:note-delete");
  await app.waitUntil(() => status(app.texts(), "笔记已删除"));
  expect(app.value(editor)).toBe("");
});

test("Ctrl zoom is bounded and resets while the editor has focus", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux" });
  await app.clear("id:markdown-editor");
  await app.type("id:markdown-editor", "缩放时保留这段文字");
  await app.keyboard.press("ctrl+=");
  await app.waitFor(zoomValue(110));
  for (let i = 0; i < 10; i++) await app.keyboard.press("ctrl+=");
  await app.waitFor(zoomValue(200));
  const titleField = app.layout(title)!;
  const notes = app.layout("id:tab-notes")!;
  const browse = app.layout("id:tab-browser")!;
  const account = app.layout("id:account-menu")!;
  const windowWidth = app.layout("id:workspace-status")!.width;
  expect(Math.abs((notes.x + browse.x + browse.width - windowWidth) / 2)).toBeLessThan(2);
  expect(titleField.x + titleField.width).toBeLessThan(notes.x);
  const underline = app.layout("id:tab-underline")!;
  expect(underline.y).toBeGreaterThan(notes.y + notes.height);
  expect(underline.height).toBe(2);
  expect(account.x + account.width).toBeLessThan(windowWidth);
  const composer = app.layout("id:assistant-composer")!;
  const statusY = app.layout("id:workspace-status")!.y;
  const thread = app.layout("id:assistant-thread");
  expect(thread?.height ?? 0).toBeGreaterThan(0);
  expect(composer.y + composer.height).toBeLessThan(statusY);
  for (const id of ["assistant-attach-pdf", "assistant-generate-image", "assistant-send"]) {
    const action = app.layout("id:" + id)!;
    expect(action.x).toBeGreaterThanOrEqual(composer.x);
    expect(action.x + action.width).toBeLessThanOrEqual(composer.x + composer.width);
  }
  await app.paste("id:assistant-input", { text: "1\n2\n3\n4\n5\n6\n7" });
  await app.waitFor("id:assistant-resize-composer");
  for (const expanded of [false, true]) {
    if (expanded) await app.press("id:assistant-resize-composer");
    const send = app.layout("id:assistant-send")!;
    expect(send.y + send.height).toBeLessThan(statusY);
    expect(app.layout("id:assistant-input")!.height).toBeGreaterThan(40);
  }
  await app.clear("id:assistant-input");
  await app.keyboard.press("alt+2");
  const addressField = "id:browser-address";
  await app.waitFor(addressField);
  expect(app.layout(addressField)!.width).toBeGreaterThan(100);
  const openButton = app.layout("id:browser-open")!;
  expect(openButton.x + openButton.width).toBeLessThan(composer.x);
  expect(app.layout("id:assistant-thread")?.height ?? 0).toBeGreaterThan(0);
  expect(app.layout("id:assistant-send")?.clipped).toBe(false);
  await app.keyboard.press("alt+1");
  await app.waitFor(editor);
  await app.keyboard.press("ctrl+-");
  await app.waitFor(zoomValue(190));
  await app.keyboard.press("ctrl+0");
  await app.waitFor(zoomValue(100));
  for (let i = 0; i < 6; i++) await app.keyboard.press("ctrl+-");
  await app.waitFor(zoomValue(50));
  expect(app.value("id:markdown-editor")).toBe("缩放时保留这段文字");
});

test("Vim Normal moves the cursor and Insert edits the same buffer", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux" });
  await app.clear(editor);
  await app.type(editor, "中🙂文");
  await app.press("id:tab-notes");
  await app.press("id:vim-mode");
  await app.waitUntil(() => !app.shows("id:vim-mode"));
  await app.waitUntil(() => status(app.texts(), "Vim · 普通"));
  expect(app.enabled(editor)).toBe(false);
  await app.keyboard.press("0");
  await app.keyboard.press("l");
  await app.keyboard.press("a");
  await app.waitUntil(() => status(app.texts(), "Vim · 插入"));
  await app.keyboard.press("x");
  const edited = app.value(editor);
  expect(edited?.replace("x", "")).toBe("中🙂文");
  expect(edited?.includes("x")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitUntil(() => status(app.texts(), "Vim · 普通"));
  expect(app.enabled(editor)).toBe(false);
  expect(app.value(editor)).toBe(edited);
  await app.press("id:tab-notes");
  await app.press("id:vim-mode");
  expect(app.enabled(editor)).toBe(true);
});
