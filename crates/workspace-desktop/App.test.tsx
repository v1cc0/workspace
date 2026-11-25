import { expect, open, test } from "nsh/test";

const editor = "id:markdown-editor";
const content = "# 新笔记\n\n中文实时预览\n\n| 列名 |\n| --- |\n| 内容 |\n\n~~已删除~~\n\n```rust\nlet value = 1;\n```\n";

test("the active Markdown block shows source and other blocks render in the same document", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux" });
  expect(app.value(editor)).toBe("# 中文笔记");
  await app.waitFor("id:markdown-document >> text:功能");
  await app.press("id:source-mode");
  await app.clear(editor);
  await app.type(editor, content);
  await app.press("id:source-mode");
  expect(app.value(editor)).toBe("```rust\nlet value = 1;\n```");
  await app.waitFor("id:markdown-document >> text:列名");
  await app.press("label:编辑段落 · 中文实时预览");
  expect(app.value(editor)).toBe("中文实时预览");
  await app.waitFor("id:markdown-document >> text:新笔记");
  await app.clear(editor);
  await app.type(editor, "中文编辑🙂");
  await app.keyboard.press("alt+down");
  expect(app.value(editor)).toBe("| 列名 |\n| --- |\n| 内容 |");
  await app.waitFor("id:markdown-document >> text:中文编辑🙂");
  await app.keyboard.press("ctrl+shift+m");
  expect(app.value(editor)).toBe(content.replace("中文实时预览", "中文编辑🙂"));
});

test("long drafts remain editable with reduced motion in a small dark window", async () => {
  const app = await open(".", { width: 800, height: 600, platform: "linux", colorScheme: "dark", reducedMotion: true });
  const draft = "中文长段落与换行\n\n".repeat(80);
  await app.press("id:source-mode");
  await app.clear(editor);
  await app.type(editor, draft);
  expect(app.value(editor)).toBe(draft);
  await app.clear(editor);
  await app.type(editor, "长文后继续编辑");
  expect(app.value(editor)).toBe("长文后继续编辑");
});

test("the account menu switches themes and dismisses on Escape", async () => {
  const app = await open(".", { platform: "linux", reducedMotion: true });
  await app.press("id:account-menu");
  await app.waitFor("id:theme-dark");
  await app.press("id:theme-dark");
  await app.press("id:account-menu");
  await app.waitFor("id:theme-light");
  await app.press("id:theme-light");
  await app.press("id:account-menu");
  await app.waitFor("id:theme-system");
  await app.keyboard.press("escape");
  expect(app.texts()).not.toContain("跟随系统");
});

test("switching to remote browsing keeps the notes draft", async () => {
  const app = await open(".", { width: 1100, height: 760, platform: "linux" });
  await app.waitFor("text:草稿仅保留在此窗口");
  expect(app.enabled("id:note-save-as")).toBe(false);
  await app.clear(editor);
  await app.type(editor, "尚未保存的笔记");
  await app.waitFor("text:有未保存的修改");
  await app.keyboard.press("alt+2");
  await app.waitFor("id:workspace-context");
  expect(app.texts()).not.toContain("有未保存的修改");
  await app.keyboard.press("alt+1");
  await app.waitFor("text:有未保存的修改");
  expect(app.value(editor)).toBe("尚未保存的笔记");
});

test("cancelling a notes window close keeps the draft editable", async () => {
  const app = await open(".", { platform: "linux" });
  await app.clear(editor);
  await app.type(editor, "尚未保存的笔记");
  app.onDialog(() => "继续编辑");
  await app.window("main").pressClose();
  expect(app.value(editor)).toBe("尚未保存的笔记");
  expect(app.enabled("id:note-save")).toBe(true);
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
