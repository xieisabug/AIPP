// Skill types - matches Rust types in src-tauri/src/skills/types.rs

export interface SkillInstallRecipeSource {
  type: 'github' | 'zip';
  repo?: string | null;
  ref: string;
  url?: string | null;
}

export interface SkillInstallRecipeDir {
  from: string;
  to: string;
}

/** fetch_official_skills 返回的安装来源和可选目录。 */
export interface OfficialSkill {
  id: string;
  name: string;
  description: string;
  version?: string | null;
  source?: SkillInstallRecipeSource | null;
  dirs?: SkillInstallRecipeDir[] | null;
  download_url?: string | null;
  source_url?: string | null;
}

/** Skill source type - identifies where the skill comes from */
export type SkillSourceType =
  | 'agents'
  | 'claude_code_skills'
  | 'codex'
  | 'copilot'
  | 'agent_plugin' // GitHub 插件包里的技能，source_display_name 为「插件 · 包名」
  | string; // Custom sources

/** Configuration for a skill source */
export interface SkillSourceConfig {
  source_type: SkillSourceType;
  display_name: string;
  paths: string[];
  file_pattern: string;
  is_enabled: boolean;
  is_builtin: boolean;
}

/** Metadata extracted from SKILL.md frontmatter */
export interface SkillMetadata {
  name: string | null;
  description: string | null;
  version: string | null;
  author: string | null;
  tags: string[];
  requires_files: string[];
}

/** A scanned skill with metadata */
export interface ScannedSkill {
  /** Unique identifier: "{source_type}:{relative_path}" */
  identifier: string;
  /** Rust 的 Custom(String) 通过 Tauri 序列化为 { custom: string }。 */
  source_type: SkillSourceType | { custom: string };
  /** Display name for the source type (from backend) */
  source_display_name: string;
  /** Absolute path to the skill file */
  file_path: string;
  /** Relative path within the source */
  relative_path: string;
  /** Extracted metadata from frontmatter */
  metadata: SkillMetadata;
  /** Display name (from metadata.name or filename) */
  display_name: string;
  /** Whether the skill file exists */
  exists: boolean;
}

/** Skill content - full content loaded on demand */
export interface SkillContent {
  identifier: string;
  content: string;
  additional_files: SkillFile[];
}

/** Additional file content for a skill */
export interface SkillFile {
  path: string;
  content: string;
}

/** Assistant's skill configuration */
export interface AssistantSkillConfig {
  id: number;
  assistant_id: number;
  skill_identifier: string;
  is_enabled: boolean;
  priority: number;
  created_time: string;
}

/** Skill with config and existence status */
export interface SkillWithConfig {
  skill: ScannedSkill | null;
  config: AssistantSkillConfig;
  exists: boolean;
}

/** Parse skill identifier to extract source type and relative path */
export function parseSkillIdentifier(identifier: string): { sourceType: SkillSourceType; relativePath: string } | null {
  const colonIndex = identifier.indexOf(':');
  if (colonIndex === -1) return null;
  
  return {
    sourceType: identifier.substring(0, colonIndex) as SkillSourceType,
    relativePath: identifier.substring(colonIndex + 1),
  };
}

type SkillSource = Pick<ScannedSkill, "identifier" | "source_type" | "source_display_name">;

function skillSourceType(skill: SkillSource): SkillSourceType {
  return typeof skill.source_type === "string" ? skill.source_type : skill.source_type.custom;
}

export function isPackSkill(skill?: SkillSource) {
  return !!skill && (skillSourceType(skill) === "agent_plugin" || skill.identifier.startsWith("agent_plugin:"));
}

/** 保留扫描结果中的原始来源名，供能力包回执匹配使用。 */
export function skillSourceLabel(skill: SkillSource): string {
  const type = skillSourceType(skill);
  // 旧版应用扫描结果和能力包都使用「插件 · 名称」，按实际来源区分。
  if (type.startsWith("managed_cli_")) {
    return skill.source_display_name.replace(/^插件\s*·\s*/, "应用 · ") || "应用";
  }
  if (isPackSkill(skill)) {
    const name = skill.source_display_name.replace(/^插件\s*·\s*/, "");
    return name ? "套件 · " + name : "套件";
  }
  return skill.source_display_name || type || "其他";
}

/** Group skills by source type */
export function groupSkillsBySource(skills: ScannedSkill[]): Map<SkillSourceType, ScannedSkill[]> {
  const groups = new Map<SkillSourceType, ScannedSkill[]>();
  
  for (const skill of skills) {
    const key = isPackSkill(skill) ? "agent_plugin:" + skill.source_display_name : skillSourceType(skill);
    const existing = groups.get(key) || [];
    existing.push(skill);
    groups.set(key, existing);
  }
  
  return groups;
}

/** 一组来源相同的 Skills（设置页列表的一个分组）。 */
export interface SkillGroup<T = ScannedSkill> {
  key: string;
  label: string;
  sourceType: SkillSourceType;
  skills: T[];
}

/** 内置来源的显示顺序；其他来源（插件包、自定义）按扫描顺序排在后面。 */
const SKILL_SOURCE_ORDER: SkillSourceType[] = ['agents', 'claude_code_skills', 'codex', 'copilot'];

/**
 * 按来源分组并排序。插件包技能的来源类型都是 agent_plugin，
 * 按显示名（「插件 · 包名」）再分开，每个插件包一组。
 */
export function orderedSkillGroups<T extends SkillSource>(skills: T[]): SkillGroup<T>[] {
  const groups = new Map<string, SkillGroup<T>>();
  for (const skill of skills) {
    const sourceType = skillSourceType(skill);
    const key = `${sourceType}:${skill.source_display_name}`;
    const group = groups.get(key);
    if (group) group.skills.push(skill);
    else groups.set(key, { key, label: skillSourceLabel(skill), sourceType, skills: [skill] });
  }
  const rank = (group: SkillGroup<T>) => {
    const index = SKILL_SOURCE_ORDER.indexOf(group.sourceType);
    return index === -1 ? SKILL_SOURCE_ORDER.length : index;
  };
  return Array.from(groups.values()).sort((a, b) => rank(a) - rank(b));
}
