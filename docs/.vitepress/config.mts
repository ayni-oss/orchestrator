import { defineConfig } from 'vitepress'
import { withMermaid } from 'vitepress-plugin-mermaid'

export default withMermaid(defineConfig({
  title: 'Ayni Orchestrator',
  description: 'Use the Orchestrator CLI to review coding plans, verify changes and publish draft pull requests.',
  srcDir: 'site',
  mermaid: {
    startOnLoad: false,
    theme: 'neutral',
    look: 'classic',
    layout: 'elk',
    htmlLabels: false,
    flowchart: { padding: 16, wrappingWidth: 180, useMaxWidth: false },
  },
  base: '/',
  cleanUrls: true,
  lastUpdated: true,
  sitemap: { hostname: 'https://orchestrator.ayni.build' },
  head: [['link', { rel: 'icon', type: 'image/svg+xml', href: '/favicon.svg' }]],
  themeConfig: {
    siteTitle: false,
    nav: [
      { text: 'Overview', link: '/' },
      { text: 'Source', link: 'https://github.com/ayni-oss/orchestrator' },
      { text: 'Ayni CLI', link: 'https://cli.ayni.build' },
    ],
    sidebar: [
      {
        text: 'Getting started',
        items: [
          { text: 'Overview', link: '/' },
          { text: 'Installation', link: '/installation' },
          { text: 'How Orchestrator works', link: '/workflows' },
        ],
      },
      {
        text: 'Operator guide',
        items: [
          { text: 'Configuration', link: '/configuration' },
          { text: 'Repository onboarding', link: '/repositories' },
          { text: 'Workspaces and projects', link: '/projects' },
          { text: 'Change requests and PRs', link: '/delivery' },
        ],
      },
      {
        text: 'Roadmap',
        items: [{ text: 'Planned alpha workflow', link: '/alpha' }],
      },
    ],
    socialLinks: [{ icon: 'github', link: 'https://github.com/ayni-oss/orchestrator' }],
    editLink: { pattern: 'https://github.com/ayni-oss/orchestrator/edit/alpha/docs/site/:path' },
    search: { provider: 'local' },
  },
}))
