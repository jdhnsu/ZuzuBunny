import { motion, LayoutGroup } from "framer-motion";
import { Icon } from "./Icon";
import type { AppView, ToolItem } from "../types";

type AppRailProps = {
  tools: ToolItem[];
  view: AppView;
  onSelectView: (view: AppView) => void;
  onOpenSettings: () => void;
};

const staggerContainer = {
  hidden: {},
  visible: {
    transition: { staggerChildren: 0.06, delayChildren: 0.08 },
  },
};

const staggerItem = {
  hidden: { opacity: 0, x: -12 },
  visible: {
    opacity: 1,
    x: 0,
    transition: { type: "spring" as const, stiffness: 500, damping: 32 },
  },
};

const logoVariant = {
  hidden: { opacity: 0, scale: 0.7 },
  visible: {
    opacity: 1,
    scale: 1,
    transition: { type: "spring" as const, stiffness: 400, damping: 25, delay: 0.04 },
  },
};

const footerVariant = {
  hidden: { opacity: 0, y: 12 },
  visible: {
    opacity: 1,
    y: 0,
    transition: { type: "spring" as const, stiffness: 400, damping: 28, delay: 0.55 },
  },
};

const pillTransition = { type: "spring" as const, stiffness: 550, damping: 35 };

export function AppRail({ tools, view, onSelectView, onOpenSettings }: AppRailProps) {
  return (
    <LayoutGroup>
      <aside className="rail" aria-label="工具导航">
        <motion.div
          className="app-mark"
          title="ZuzuBunny"
          variants={logoVariant}
          initial="hidden"
          animate="visible"
        >
          <img src="/zuzu.svg" alt="ZuzuBunny" />
        </motion.div>

        <motion.nav
          className="rail-nav"
          variants={staggerContainer}
          initial="hidden"
          animate="visible"
        >
          <motion.button
            key="home"
            className={view === "home" ? "rail-button active" : "rail-button"}
            title="Zuzu AI"
            aria-label="Zuzu AI"
            type="button"
            onClick={() => onSelectView("home")}
            variants={staggerItem}
          >
            {view === "home" && (
              <motion.div
                layoutId="rail-pill"
                className="rail-pill-bg"
                transition={pillTransition}
              />
            )}
            <Icon name="spark" />
          </motion.button>

          {tools.map((tool) => (
            <motion.button
              key={tool.id}
              className={view === tool.id ? "rail-button active" : "rail-button"}
              title={tool.title}
              aria-label={tool.title}
              onClick={() => onSelectView(tool.id)}
              type="button"
              variants={staggerItem}
            >
              {view === tool.id && (
                <motion.div
                  layoutId="rail-pill"
                  className="rail-pill-bg"
                  transition={pillTransition}
                />
              )}
              <Icon name={tool.id} />
            </motion.button>
          ))}
        </motion.nav>

        <motion.button
          className="rail-button rail-footer"
          title="设置"
          aria-label="设置"
          type="button"
          onClick={onOpenSettings}
          variants={footerVariant}
          initial="hidden"
          animate="visible"
        >
          <Icon name="settings" />
        </motion.button>
      </aside>
    </LayoutGroup>
  );
}
