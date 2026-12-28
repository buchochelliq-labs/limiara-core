import inventory from "../inventory.json";
import ownership from "../owners.json";

const preview = process.env.DOCS_DEPLOYMENT_ENV === "preview";
const canonicalOrigin = "https://docs.limiara.org";

// The address of a heading, made as the Zensical build makes it (Python-Markdown's
// default), so that one link works on both sites: "Today's visits" is
// #todays-visits, and "1. Register" is #1-register.
const slugify = (title: string) =>
  title
    .normalize("NFKD")
    .replace(/[^\x00-\x7F]/g, "")
    .replace(/[^\w\s-]/g, "")
    .trim()
    .toLowerCase()
    .replace(/[-\s]+/g, "-");

// Pages kept in the repository and off the site.
const withheld = inventory.entries.filter((entry) => entry.publication !== "public").map((entry) => entry.path);

type Token = { type: string; attrGet(name: string): string | null; children: Token[] | null };

// A link to a page that is not on the site is shown as its words alone.
const plainWithheldLinks = (md: { core: { ruler: { push(name: string, rule: (state: { tokens: Token[]; env: { relativePath?: string } }) => void): void } } }) => {
  md.core.ruler.push("withheld-links", (state) => {
    const page = new URL(state.env.relativePath ?? "", "https://docs.invalid/");
    for (const token of state.tokens) {
      const open: boolean[] = [];
      token.children = token.children?.filter((child) => {
        if (child.type === "link_open") {
          const target = new URL(child.attrGet("href") ?? "", page);
          const path = decodeURIComponent(target.pathname.slice(1)).replace(/\.(md|html)$/, "");
          open.push(target.host === page.host && withheld.includes(`${path}.md`));
          return !open.at(-1);
        }
        return child.type !== "link_close" || !open.pop();
      }) ?? null;
    }
  });
};

export default {
  srcDir: "../../docs",
  srcExclude: withheld,
  // What the theme says about a page travels with that page alone.
  transformPageData(page: { relativePath: string; frontmatter: Record<string, unknown> }) {
    const entry = inventory.entries.find(({ path }) => path === page.relativePath);
    if (!entry) return;
    page.frontmatter.governance = {
      status: entry.productStatus,
      audiences: entry.audiences,
      owner: ownership.owners[entry.owner as keyof typeof ownership.owners].name
    };
  },
  publicDir: "../../docs/public",
  title: "Limiara",
  description: "Limiara keeps customers, jobs and your day in one place, on your own server or one phone.",
  lang: "en-GB",
  // The menus go once into a file of their own, not into every page.
  metaChunk: true,
  cleanUrls: true,
  markdown: { anchor: { slugify }, config: plainWithheldLinks },
  lastUpdated: true,
  sitemap: { hostname: canonicalOrigin },
  head: [
    ["meta", { name: "theme-color", content: "#16423c" }],
    ["meta", { property: "og:type", content: "website" }],
    ["meta", { property: "og:site_name", content: "Limiara documentation" }],
    ["meta", { property: "og:title", content: "Limiara documentation" }],
    ["meta", { property: "og:description", content: "Limiara keeps customers, jobs and your day in one place, on your own server or one phone." }],
    ["meta", { property: "og:url", content: canonicalOrigin }],
    ["meta", { name: "twitter:card", content: "summary" }],
    ...(preview ? [["meta", { name: "robots", content: "noindex, nofollow" }]] : [])
  ],
  themeConfig: {
    logo: "/architecture-overview.svg",
    siteTitle: "Limiara docs",
    nav: [
      {
        text: "Product",
        items: [
          { text: "Using Limiara", link: "/guide/using/" },
          { text: "What Limiara does", link: "/product/overview" },
          { text: "Jobs, visits and Today", link: "/product/field-service" },
          { text: "What's new", link: "/releases/whats-new" }
        ]
      },
      {
        text: "Administer",
        items: [
          { text: "Who may do what", link: "/admin/" },
          { text: "People and access", link: "/admin/people-and-access" },
          { text: "Objects and fields", link: "/admin/objects-and-fields" },
          { text: "Recycle bin and backups", link: "/admin/recycle-bin-and-backups" }
        ]
      },
      {
        text: "Build",
        items: [
          { text: "Get started", link: "/guide/getting-started" },
          { text: "How the parts fit together", link: "/architecture/" },
          { text: "Build a plugin", link: "/plugins/objects" },
          { text: "API reference", link: "/api/reference" }
        ]
      },
      {
        text: "Operate",
        items: [
          { text: "Start a server", link: "/operations/local-startup" },
          { text: "Configuration", link: "/operations/configuration" },
          { text: "Backup and restore", link: "/operations/backup-restore" },
          { text: "Security", link: "/security/" },
          { text: "Support", link: "/support/" }
        ]
      },
      {
        text: "Contribute",
        items: [
          { text: "Documentation", link: "/contributing/documentation" },
          { text: "Adding a language", link: "/contributing/adding-a-language" },
          { text: "Quality gates", link: "/guide/documentation-quality" },
          { text: "Dependency updates", link: "/development/web-dependencies" },
          { text: "Releases and versions", link: "/releases/" }
        ]
      }
    ],
    sidebar: {
      // For people who use the app. Before "/guide/", which would match it too.
      "/guide/using/": [
        {
          text: "Using Limiara",
          items: [
            { text: "About this guide", link: "/guide/using/" },
            { text: "Start on your iPhone", link: "/guide/using/start-on-your-iphone" },
            { text: "Your first customer", link: "/guide/using/first-customer" },
            { text: "A job and its visits", link: "/guide/using/jobs-and-visits" },
            { text: "Your day", link: "/guide/using/your-day" }
          ]
        },
        {
          text: "Everyday tasks",
          items: [
            { text: "Calls, messages, directions", link: "/guide/using/calls-messages-directions" },
            { text: "Notes, tasks and calls", link: "/guide/using/notes-and-tasks" },
            { text: "Calendar, tables and boards", link: "/guide/using/calendar-tables-boards" },
            { text: "From an enquiry to work", link: "/guide/using/sales" },
            { text: "Finding things", link: "/guide/using/finding-things" }
          ]
        },
        {
          text: "Keep it safe",
          items: [
            { text: "Undo a mistake", link: "/guide/using/undo-and-recycle-bin" },
            { text: "Back up and restore", link: "/guide/using/backups" },
            { text: "Settings and privacy", link: "/guide/using/settings-and-privacy" },
            { text: "No signal", link: "/guide/using/no-signal" },
            { text: "Common problems", link: "/guide/using/common-problems" }
          ]
        }
      ],
      "/product/": [
        {
          text: "Product",
          items: [
            { text: "What Limiara does", link: "/product/overview" }
          ]
        },
        {
          text: "Work with records",
          items: [
            { text: "Jobs, visits and Today", link: "/product/field-service" },
            { text: "Leads and opportunities", link: "/product/sales" },
            { text: "Tasks, events and calls", link: "/product/activities" },
            { text: "Tables, boards and calendars", link: "/product/record-views" }
          ]
        },
        {
          text: "How the screens work",
          items: [
            { text: "Application shell", link: "/product/application-shell" },
            { text: "UI foundations", link: "/product/ui-foundations" },
            { text: "Small screens", link: "/product/responsive-behaviour" }
          ]
        },
        {
          text: "Background",
          collapsed: true,
          items: [
            { text: "Contacts UX benchmark", link: "/product/contacts-ux-benchmark" }
          ]
        }
      ],
      "/admin/": [
        {
          text: "Administrator's guide",
          items: [
            { text: "Who may do what", link: "/admin/" },
            { text: "People and access", link: "/admin/people-and-access" },
            { text: "Objects and fields", link: "/admin/objects-and-fields" },
            { text: "Rules, actions and automations", link: "/admin/rules-and-automations" },
            { text: "Plugins and API clients", link: "/admin/plugins" },
            { text: "Settings and languages", link: "/admin/settings-and-languages" },
            { text: "Devices", link: "/admin/devices" },
            { text: "Recycle bin and backups", link: "/admin/recycle-bin-and-backups" }
          ]
        }
      ],
      "/guide/": [
        {
          text: "Start",
          items: [
            { text: "Get started", link: "/guide/getting-started" }
          ]
        },
        {
          text: "Working on these pages",
          items: [
            { text: "Documentation workflow", link: "/guide/documentation-workflow" },
            { text: "Quality gates", link: "/guide/documentation-quality" }
          ]
        }
      ],
      "/architecture/": [
        {
          text: "Architecture",
          items: [
            { text: "How the parts fit together", link: "/architecture/" },
            { text: "Open-core boundary", link: "/architecture/open-core" },
            { text: "Customisation", link: "/architecture/customisation-model" },
            { text: "Persistence and indexing", link: "/architecture/persistence-and-indexing" },
            { text: "Public ids", link: "/architecture/id-design" },
            { text: "External service plugins", link: "/architecture/service-plugins" },
            { text: "OData", link: "/architecture/odata" }
          ]
        },
        {
          text: "Screens from metadata",
          items: [
            { text: "Metadata-driven UI", link: "/architecture/metadata-driven-ui" },
            { text: "Metadata resolution", link: "/architecture/metadata-resolution" },
            { text: "Metadata delivery", link: "/architecture/metadata-delivery" },
            { text: "Forms and actions", link: "/architecture/metadata-interactions" },
            { text: "Host component registry", link: "/architecture/host-component-registry" },
            { text: "Plugin UI contracts", link: "/architecture/plugin-ui-contracts" }
          ]
        },
        {
          text: "Background",
          collapsed: true,
          items: [
            { text: "Competitor parity check", link: "/architecture/competitor-parity" },
            { text: "Salesforce as an oracle", link: "/architecture/salesforce-as-architecture-oracle" },
            { text: "Metadata UI research", link: "/architecture/metadata-ui-competitor-research" }
          ]
        }
      ],
      "/plugins/": [
        {
          text: "Build a plugin",
          items: [
            { text: "Declaring objects", link: "/plugins/objects" },
            { text: "Native plugins", link: "/plugins/native-plugin" },
            { text: "Device plugins", link: "/plugins/device-plugins" },
            { text: "Extending other plugins", link: "/plugins/extensions" },
            { text: "Dependency reasons", link: "/plugins/dependencies" },
            { text: "Supply chain", link: "/plugins/supply-chain" },
            { text: "Wasm contract", link: "/plugins/wasm" }
          ]
        }
      ],
      "/api/": [
        {
          text: "API and events",
          items: [
            { text: "API reference", link: "/api/reference" },
            { text: "Objects", link: "/api/objects" },
            { text: "Recycle bin", link: "/api/recycle-bin" },
            { text: "Photos and signatures", link: "/api/record-files" },
            { text: "Contacts", link: "/api/contacts" },
            { text: "Device", link: "/api/device" },
            { text: "Events", link: "/api/events" }
          ]
        }
      ],
      "/operations/": [
        {
          text: "Run a server",
          items: [
            { text: "Configuration", link: "/operations/configuration" },
            { text: "Migrations", link: "/operations/migrations" },
            { text: "Backup and restore", link: "/operations/backup-restore" }
          ]
        },
        {
          text: "On your own computer",
          items: [
            { text: "Local startup", link: "/operations/local-startup" },
            { text: "First boot and recovery", link: "/operations/first-boot-and-recovery" },
            { text: "Local identity", link: "/operations/local-identity" }
          ]
        },
        {
          text: "The iPhone app",
          items: [
            { text: "Test builds (TestFlight)", link: "/operations/testflight" },
            { text: "Battery use", link: "/operations/battery" },
            { text: "iOS on Windows with pippwin", link: "/operations/ios-from-windows" }
          ]
        },
        {
          text: "This site",
          items: [
            { text: "Documentation publishing", link: "/operations/docs-publishing" }
          ]
        }
      ],
      "/security/": [
        {
          text: "Security and privacy",
          items: [
            { text: "What protects your data", link: "/security/" },
            { text: "GDPR and privacy", link: "/security/gdpr-and-privacy" },
            { text: "Threat model", link: "/threat-model/phase-1" }
          ]
        }
      ],
      "/threat-model/": [
        {
          text: "Security and privacy",
          items: [
            { text: "Threat model", link: "/threat-model/phase-1" },
            { text: "What protects your data", link: "/security/" },
            { text: "GDPR and privacy", link: "/security/gdpr-and-privacy" }
          ]
        }
      ],
      "/support/": [
        {
          text: "Support",
          items: [
            { text: "Get help and report issues", link: "/support/" }
          ]
        }
      ],
      "/contributing/": [
        {
          text: "Contribute",
          items: [
            { text: "Documentation", link: "/contributing/documentation" },
            { text: "Adding a language", link: "/contributing/adding-a-language" }
          ]
        }
      ],
      "/development/": [
        {
          text: "Development",
          items: [
            { text: "Web dependencies", link: "/development/web-dependencies" },
            { text: "Rust dependencies", link: "/development/rust-dependencies" },
            { text: "UI metadata validation", link: "/development/ui-metadata-validation" }
          ]
        }
      ],
      "/releases/": [
        {
          text: "Releases",
          items: [
            { text: "What's new", link: "/releases/whats-new" },
            { text: "Versions and releases", link: "/releases/" }
          ]
        }
      ],
      "/spikes/": [
        {
          text: "Background",
          items: [
            { text: "Documentation platform evaluation", link: "/spikes/docs-platform-evaluation" }
          ]
        }
      ]
    },
    search: {
      provider: "local"
    },
    footer: {
      message: "Repository-owned documentation for the Limiara community.",
      copyright: "Limiara contributors"
    }
  }
};
