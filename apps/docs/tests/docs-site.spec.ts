import { expect, test } from "@playwright/test";

async function expectNoHorizontalOverflow(page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
}

test("home exposes keyboard landmarks and reflows", async ({ page }, testInfo) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1 })).toContainText("Limiara");
  await expect(page.getByRole("main")).toBeVisible();
  await expectNoHorizontalOverflow(page);

  await page.keyboard.press("Tab");
  const skipLink = page.getByRole("link", { name: "Skip to content" });
  await expect(skipLink).toBeFocused();

  if (testInfo.project.name === "mobile-reflow") {
    await expect(page.getByRole("navigation", { name: "Main Navigation" })).toBeHidden();
    const menu = page.getByRole("button", { name: "mobile navigation" });
    await menu.click();
    await expect(menu).toHaveAttribute("aria-expanded", "true");
    await expect(page.getByRole("button", { name: "Product", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "Build", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "Operate", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "Contribute", exact: true })).toBeVisible();
  } else {
    await expect(page.getByRole("navigation", { name: "Main Navigation" })).toBeVisible();
  }
});

test("local search is labelled and returns repository content", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: /Search/ }).click();
  const search = page.getByRole("searchbox");
  await search.fill("metadata");
  await expect(page.getByRole("listbox")).toBeVisible();
  await expect(page.getByRole("option", { name: "UI metadata conformance validation", exact: true })).toBeVisible();
});

test("theme and reduced-motion preferences remain operable", async ({ page }, testInfo) => {
  await page.emulateMedia({ reducedMotion: "reduce", colorScheme: "light" });
  await page.goto("/");
  expect(await page.evaluate(() => matchMedia("(prefers-reduced-motion: reduce)").matches)).toBe(true);
  if (testInfo.project.name === "mobile-reflow") {
    await page.getByRole("button", { name: "mobile navigation" }).click();
  }
  const switcher = page.getByRole("switch", { name: "Switch to dark theme" });
  await switcher.click();
  await expect(page.locator("html")).toHaveClass(/dark/);
  const duration = await page.locator(".VPNavBar").evaluate((element) => getComputedStyle(element).transitionDuration);
  expect(Number.parseFloat(duration)).toBeLessThanOrEqual(0.01);
});

test("API reference documents only the approved public operation", async ({ page }) => {
  await page.goto("/api/reference");
  await expect(page.getByRole("main")).toBeVisible();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("API reference");
  await expect(page.getByText("/health/live", { exact: true })).toBeVisible();
  await expect(page.getByText("getLiveness", { exact: true })).toBeVisible();
  await expectNoHorizontalOverflow(page);
});

test("unknown routes render a navigable 404 page", async ({ page }) => {
  const response = await page.goto("/definitely-not-a-page");
  expect(response?.status()).toBe(404);
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page.getByRole("link", { name: /home/i })).toBeVisible();
});

const statusPages = [
  { status: "planned", path: "/adr/0050-arrival-updates", notice: "Not built yet" },
  { status: "experimental", path: "/architecture/odata", notice: "May still change" },
  { status: "historical", path: "/architecture/competitor-parity", notice: "Background, not current guidance" },
  { status: "shipped", path: "/operations/migrations", notice: null },
  { status: "mixed", path: "/product/overview", notice: null }
];

for (const { status, path, notice } of statusPages) {
  test(`status ${status}: the page says ${notice ? `"${notice}"` : "nothing"} on top and who looks after it at the foot`, async ({ page }) => {
    await page.goto(path);
    const heading = page.getByRole("heading", { level: 1 });
    await expect(heading).toBeVisible();
    const top = page.getByRole("complementary", { name: "Document status" });
    if (notice) {
      await expect(top).toHaveCount(1);
      await expect(top).toBeVisible();
      await expect(top).toHaveText(notice);
      expect((await top.boundingBox()).y).toBeLessThan((await heading.boundingBox()).y);
      const lines = await top.evaluate((element) => {
        const range = document.createRange();
        range.selectNodeContents(element);
        return range.getClientRects().length;
      });
      expect(lines).toBe(1);
    } else {
      await expect(top).toHaveCount(0);
    }

    const foot = page.getByRole("complementary", { name: "About this page" });
    await expect(foot).toHaveCount(1);
    await expect(foot).toBeVisible();
    await expect(foot).toContainText(/^\s*Looked after by \S.*, for \S.*\./);
    await expect(foot.getByRole("link", { name: "How status and ownership work" })).toBeVisible();
    const content = await page.locator(".vp-doc").boundingBox();
    expect((await foot.boundingBox()).y).toBeGreaterThanOrEqual(content.y + content.height);
    await expectNoHorizontalOverflow(page);

    // Text at twice its size is still whole: nothing is cut off or pushed out.
    await page.evaluate(() => { document.documentElement.style.fontSize = "200%"; });
    for (const part of notice ? [top, foot] : [foot]) {
      expect(await part.evaluate((element) => element.scrollWidth <= element.clientWidth && element.scrollHeight <= element.clientHeight)).toBe(true);
    }
  });
}

test("the foot names the owner and the readers", async ({ page }) => {
  await page.goto("/architecture/odata");
  const foot = page.getByRole("complementary", { name: "About this page" });
  await expect(foot).toContainText("Looked after by API and event platform, for architects and plugin developers.");
  await foot.getByRole("link", { name: "How status and ownership work" }).click();
  await expect(page).toHaveURL(/\/contributing\/documentation#choose-the-audience-and-status-first$/);
});

test("the home page carries no status and no owner", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page.getByRole("complementary", { name: "Document status" })).toHaveCount(0);
  await expect(page.getByRole("complementary", { name: "About this page" })).toHaveCount(0);
  await expect(page.getByText("How status and ownership work")).toHaveCount(0);
});
