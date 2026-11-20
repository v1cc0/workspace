import { expect, open, test } from "nsh/test";

test("Chinese Markdown edits reach the native preview", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux" });
  await app.clear("id:markdown-editor");
  await app.type("id:markdown-editor", "# 新笔记\n\n中文实时预览\n\n| 列名 |\n| --- |\n| 内容 |\n\n~~已删除~~\n\n```rust\nlet value = 1;\n```\n");
  await app.waitFor("id:markdown-preview >> text:新笔记");
  expect(app.texts()).toContain("中文实时预览");
  expect(app.texts()).toContain("列名");
  expect(app.texts()).toContain("已删除");
  await app.clear("id:markdown-editor");
  expect(app.texts()).not.toContain("中文实时预览");
  await app.type("id:markdown-editor", "重新编辑");
  await app.waitFor("id:markdown-preview >> text:重新编辑");
});

test("long drafts remain editable with reduced motion in a small dark window", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", colorScheme: "dark", reducedMotion: true });
  const draft = "中文长段落与换行\n\n".repeat(80);
  await app.clear("label:Markdown 编辑器");
  await app.type("label:Markdown 编辑器", draft);
  expect(app.value("id:markdown-editor")).toBe(draft);
  await app.scroll("label:Markdown 预览", 2000);
  await app.clear("id:markdown-editor");
  await app.type("id:markdown-editor", "长文后继续编辑");
  await app.waitFor("id:markdown-preview >> text:长文后继续编辑");
});

test("switching to remote browsing keeps the notes draft", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux" });
  await app.clear("id:markdown-editor");
  await app.type("id:markdown-editor", "尚未保存的笔记");
  await app.keyboard.press("alt+2");
  await app.waitFor("id:browser-status");
  await app.keyboard.press("alt+1");
  expect(app.value("id:markdown-editor")).toBe("尚未保存的笔记");
});

test("Ctrl zoom is bounded and resets while the editor has focus", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux" });
  await app.clear("id:markdown-editor");
  await app.type("id:markdown-editor", "缩放时保留这段文字");
  await app.keyboard.press("ctrl+=");
  await app.waitFor("text:缩放 110%");
  for (let i = 0; i < 6; i++) await app.keyboard.press("ctrl+=");
  await app.waitFor("text:缩放 160%");
  await app.keyboard.press("ctrl+-");
  await app.waitFor("text:缩放 150%");
  await app.keyboard.press("ctrl+0");
  await app.waitFor("text:缩放 100%");
  for (let i = 0; i < 3; i++) await app.keyboard.press("ctrl+-");
  await app.waitFor("text:缩放 80%");
  expect(app.value("id:markdown-editor")).toBe("缩放时保留这段文字");
});

test("Vim Normal moves the cursor and Insert edits the same buffer", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux" });
  const editor = "id:markdown-editor";
  await app.clear(editor);
  await app.type(editor, "中🙂文");
  await app.press("id:vim-mode");
  await app.waitFor("text:Vim · 普通");
  expect(app.enabled(editor)).toBe(false);
  await app.keyboard.press("0");
  await app.keyboard.press("l");
  await app.keyboard.press("a");
  await app.waitFor("text:Vim · 插入");
  await app.keyboard.press("x");
  const edited = app.value(editor);
  expect(edited?.replace("x", "")).toBe("中🙂文");
  expect(edited?.includes("x")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("text:Vim · 普通");
  expect(app.enabled(editor)).toBe(false);
  expect(app.value(editor)).toBe(edited);
  await app.press("id:vim-mode");
  expect(app.enabled(editor)).toBe(true);
});
