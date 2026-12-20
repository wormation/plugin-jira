// Executed by flows.py from the compatible Admin UI checkout.
import { chromium, expect } from '@playwright/test'
import { createServer } from 'vite'

const server = await createServer({
  cacheDir: process.env.JIRA_CACHE,
  server: { host: '127.0.0.1', port: 0 },
})
await server.listen()
const browser = await chromium.launch({ headless: true })
try {
  const page = await browser.newPage({ viewport: { width: 1600, height: 980 } })
  const url = `${server.resolvedUrls.local[0]}flows/${process.env.JIRA_DRAFT}`
  await page.goto(url, { waitUntil: 'networkidle' })
  await page.getByLabel('Email', {exact: true}).fill(process.env.TEST_EMAIL)
  await page.getByLabel('Password', {exact: true}).fill(process.env.TEST_PASSWORD)
  await page.getByRole('button', {name: 'Sign in', exact: true}).click()
  await page.locator('.rm-node').first().waitFor()
  for (const [id, label, operation, field] of [
    ['version', 'Jira Releases', 'Create release', 'projectId'],
    ['component', 'Jira Components', 'Create component', 'project'],
    ['assign', 'Jira Issues', 'Update issue', 'fixVersions'],
  ]) {
    const control = key => page.locator(`#${id}-${key}`)
    await page.locator('.rm-node').filter({ hasText: label }).first().locator('.node-tile').dblclick()
    await expect(page.locator('.config .field').first().locator('label')).toHaveAttribute('for', `${id}-credential`)
    await expect(control('credential')).toContainText('Jira fixture')
    await expect(control('operation')).toContainText(operation)
    await expect(control(field)).toBeVisible()
    await expect(control('useRawData')).not.toBeChecked()
    await control('operation').press('Enter')
    await page.getByRole('option', {name: /^Get /}).first().click()
    await expect(control(field)).toHaveCount(0)
    await expect(control('credential')).toContainText('Jira fixture')
    await page.keyboard.press('Escape')
    console.log(`${label}: saved operation, conditional fields and connection retention passed`)
  }
} finally {
  await browser.close()
  await server.close()
}
