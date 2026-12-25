import inventory from "../inventory.json";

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

export default {
  srcDir: "../../docs",
  srcExclude: inventory.entries.filter((entry) => entry.publication !== "public").map((entry) => entry.path),
  publicDir: "../../docs/public",
  title: "Limiara",
  description: "Limiara keeps customers, jobs and your day in one place, on your own server or one phone.",
  lang: "en-GB",
  // The menus go once into a file of their own, not into every page.
  metaChunk: true,
  cleanUrls: true,
  markdown: { anchor: { slugify } },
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
          { text: "What's new", link: "/releases/whats-new" },
          { text: "Roadmap", link: "/roadmap/README" }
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
          { text: "API reference", link: "/api/reference" },
          { text: "Decisions", link: "/adr/0001-modular-monolith-first" }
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
      "/adr/": [
        {
          text: "Foundations",
          collapsed: false,
          items: [
            { text: "Modular monolith first", link: "/adr/0001-modular-monolith-first" },
            { text: "PostgreSQL RLS tenancy", link: "/adr/0003-postgresql-rls-tenancy" },
            { text: "Transactional outbox and events", link: "/adr/0004-transactional-outbox-and-events" },
            { text: "Control plane and data plane", link: "/adr/0007-control-plane-and-data-plane" },
            { text: "Swappable storage backends", link: "/adr/0013-swappable-storage-backends" },
            { text: "VitePress for repository-owned documentation", link: "/adr/0008-vitepress-documentation-platform" }
          ]
        },
        {
          text: "Objects and records",
          collapsed: false,
          items: [
            { text: "Metadata-driven objects over generic record storage", link: "/adr/0015-metadata-driven-objects" },
            { text: "Standard record fields", link: "/adr/0014-standard-record-fields" },
            { text: "Record ownership and sharing", link: "/adr/0016-record-sharing" },
            { text: "Field history tracking", link: "/adr/0017-field-history" },
            { text: "Formula language and validation rules", link: "/adr/0021-formulas-and-validation-rules" },
            { text: "Master-detail relationships", link: "/adr/0025-master-detail-relationships" },
            { text: "Roll-up summary fields", link: "/adr/0026-rollup-summary-fields" },
            { text: "Related lists and lookup filters", link: "/adr/0028-related-lists-and-lookup-filters" },
            { text: "Record drafts", link: "/adr/0036-record-drafts" },
            { text: "Photos and signatures on a record", link: "/adr/0055-photos-and-signatures" },
            { text: "One recycle bin for the whole workspace", link: "/adr/0056-one-recycle-bin" }
          ]
        },
        {
          text: "Automation, search and integration",
          collapsed: false,
          items: [
            { text: "Record-triggered automation", link: "/adr/0022-record-triggered-automation" },
            { text: "Quick actions and global New", link: "/adr/0032-quick-actions" },
            { text: "Record query language", link: "/adr/0019-record-query-language" },
            { text: "Global search", link: "/adr/0020-global-search" },
            { text: "Saved reports", link: "/adr/0027-saved-reports" },
            { text: "Change data capture and incremental sync", link: "/adr/0018-change-data-capture" },
            { text: "Integration APIs", link: "/adr/0023-integration-apis" }
          ]
        },
        {
          text: "Plugins",
          collapsed: false,
          items: [
            { text: "Plugin execution modes", link: "/adr/0002-plugin-execution-modes" },
            { text: "Plugin worker contributions", link: "/adr/0009-plugin-worker-contributions" },
            { text: "Plugin execution context", link: "/adr/0010-plugin-execution-context" },
            { text: "Plugins extending other plugins", link: "/adr/0012-plugin-extensions" },
            { text: "Plugin capability grants", link: "/adr/0040-plugin-capability-grants" }
          ]
        },
        {
          text: "Screens, themes and languages",
          collapsed: false,
          items: [
            { text: "Platform UX direction and customisation layers", link: "/adr/0011-platform-ux-direction" },
            { text: "Metadata-driven UI composition and extension security", link: "/adr/0005-ui-extension-security" },
            { text: "Guided create", link: "/adr/0046-guided-create" },
            { text: "Themes", link: "/adr/0047-themes" },
            { text: "Dashboards and widgets", link: "/adr/0048-dashboards" },
            { text: "Languages", link: "/adr/0042-languages" },
            { text: "Suggested label translations", link: "/adr/0043-suggested-label-translations" }
          ]
        },
        {
          text: "Phones and offline work",
          collapsed: false,
          items: [
            { text: "Limiara on the phone", link: "/adr/0024-limiara-on-device" },
            { text: "Device sign-in and revocation", link: "/adr/0029-device-sign-in" },
            { text: "Content-free push notifications", link: "/adr/0030-push-notifications" },
            { text: "Record ids assigned by devices", link: "/adr/0031-device-assigned-record-ids" },
            { text: "Voice input on the phone", link: "/adr/0051-voice-input" },
            { text: "Add to Contacts on the phone", link: "/adr/0052-add-to-contacts" },
            { text: "Notifications the phone writes, and the visit in progress on the lock screen", link: "/adr/0054-notifications-the-phone-writes" }
          ]
        },
        {
          text: "Assistants",
          collapsed: false,
          items: [
            { text: "The assistant bridge", link: "/adr/0034-assistant-bridge" },
            { text: "Assistant knowledge from Teialo", link: "/adr/0044-assistant-knowledge" }
          ]
        },
        {
          text: "Contacts, sales and field service",
          collapsed: false,
          items: [
            { text: "Contacts on the object engine", link: "/adr/0035-contacts-on-the-object-engine" },
            { text: "The customer model", link: "/adr/0045-customer-model" },
            { text: "Activities", link: "/adr/0033-activities" },
            { text: "Sales: leads, opportunities and pipelines", link: "/adr/0037-sales-pipeline" },
            { text: "Field service", link: "/adr/0041-field-service" },
            { text: "Arrival updates for customers", link: "/adr/0050-arrival-updates" },
            { text: "Picking the door: house number, building and unit after the street", link: "/adr/0053-picking-the-door" }
          ]
        },
        {
          text: "Privacy, administration and open core",
          collapsed: false,
          items: [
            { text: "Personal data protection", link: "/adr/0038-personal-data-protection" },
            { text: "Object areas and administration", link: "/adr/0039-object-areas-and-administration" },
            { text: "Entitlements and open-core boundary", link: "/adr/0006-entitlements-and-open-core-boundary" },
            { text: "Entitlements: the features a workspace may use", link: "/adr/0049-entitlements" }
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
      "/roadmap/": [
        {
          text: "Roadmap",
          items: [
            { text: "Active roadmap", link: "/roadmap/README" }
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
      provider: "local",
      options: {
        // Decision records are long and were most of the index. Search finds
        // each one by its title; the page itself holds the rest.
        _render(src: string, env: { relativePath?: string }, md: { render(src: string, env: unknown): string }) {
          if (!env.relativePath?.startsWith("adr/")) return md.render(src, env);
          const title = src.split("\n").find((line) => line.startsWith("# "));
          return title ? md.render(title, env) : "";
        }
      }
    },
    editLink: {
      pattern: "https://github.com/buchochelliq-labs/limiara-core/edit/main/docs/:path",
      text: "Edit this page on GitHub"
    },
    socialLinks: [
      { icon: "github", link: "https://github.com/buchochelliq-labs/limiara-core" }
    ],
    footer: {
      message: "Repository-owned documentation for the Limiara community.",
      copyright: "Limiara contributors"
    }
  }
};
