import { Icon } from "./Icon";
import { ZuzuLogo } from "./ZuzuLogo";
import type { AppView, ToolItem } from "../types";

type AppRailProps = {
  tools: ToolItem[];
  view: AppView;
  onSelectView: (view: AppView) => void;
  onOpenSettings: () => void;
};

export function AppRail({ tools, view, onSelectView, onOpenSettings }: AppRailProps) {
  return (
    <aside className="rail" aria-label="工具导航">
      <div className="app-mark" title="ZuzuBunny">
        <ZuzuLogo />
      </div>
      <nav className="rail-nav">
        <button
          className={view === "home" ? "rail-button active" : "rail-button"}
          title="Zuzu AI"
          aria-label="Zuzu AI"
          type="button"
          onClick={() => onSelectView("home")}
        >
          <Icon name="spark" />
        </button>
        {tools.map((tool) => (
          <button
            key={tool.id}
            className={view === tool.id ? "rail-button active" : "rail-button"}
            title={tool.title}
            aria-label={tool.title}
            onClick={() => onSelectView(tool.id)}
            type="button"
          >
            <Icon name={tool.id} />
          </button>
        ))}
      </nav>
      <button
        className="rail-button rail-footer"
        title="设置"
        aria-label="设置"
        type="button"
        onClick={onOpenSettings}
      >
        <Icon name="settings" />
      </button>
    </aside>
  );
}
