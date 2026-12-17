import { t } from './i18n.ts';
/** Settings' map, kept apart from settings.ts so the command palette can list pages without loading the page. */

export type SettingsPage = 'recommended' | 'general' | 'notifications' | 'appearance' | 'voice' | 'agents' | 'local-models' | 'providers' | 'teams' | 'routing' | 'schedules' | 'tools' | 'tool-health' | 'skills' | 'rules' | 'commits' | 'cloud' | 'remote' | 'github' | 'pandaos' | 'about';
/** A page id, or a section id that lands on the section's first page. */
export type SettingsSection = SettingsPage | 'connections' | 'git';

/** The left column. A section with several pages shows them in a segmented control; every page keeps its old
 * id, so `show('providers')` and any older deep link land on it. Schedules stays its own section because it is
 * the one page of live work (runs, history, pause) rather than preferences. */
export const SECTIONS: { id: SettingsSection; label: string; icon: string; pages: { id: SettingsPage; label: string; keywords?: string }[] }[] = [
  { id: 'recommended', label: t('Recommended'), icon: 'spark', pages: [{ id: 'recommended', label: t('Recommended'), keywords: 'suggested suggestions setup checklist get started' }] },
  { id: 'general', label: t('General'), icon: 'settings', pages: [{ id: 'general', label: t('General'), keywords: 'interface size zoom text size font shortcut keyboard launcher density compact crash restart recovery report unsent messages drafts keep unsent drafts clear saved drafts secret' }] },
  { id: 'notifications', label: t('Notifications'), icon: 'chat', pages: [{ id: 'notifications', label: t('Notifications'), keywords: 'notify notification notifications sound approval input answer alert chime focus unfocused banner privacy' }] },
  { id: 'appearance', label: t('Appearance'), icon: 'sun', pages: [{ id: 'appearance', label: t('Appearance'), keywords: 'wallpaper theme dark light accent color colour vsix vs code theme solid surfaces window glass translucent transparency vibrancy liquid glass blur' }] },
  { id: 'voice', label: 'Voice', icon: 'mic', pages: [{ id: 'voice', label: 'Voice', keywords: 'voice dictation dictate microphone mic speech STT speech-to-text transcription transcribe model whisper parakeet download language shortcut' }] },
  { id: 'agents', label: t('Agents'), icon: 'bot', pages: [{ id: 'agents', label: t('Harnesses'), keywords: 'install default agent harness cli prewarm warm up claude ahead start faster' }, { id: 'providers', label: t('Providers'), keywords: 'api key key sign in login log in env environment variables connection' }, { id: 'teams', label: t('Agent teams'), keywords: 'team roster workers architect' }, { id: 'routing', label: t('Model routing'), keywords: 'router panda router cheap balanced best quality' }] },
  { id: 'local-models', label: 'Local Models', icon: 'chip', pages: [{ id: 'local-models', label: 'Local Models', keywords: 'local models ollama mlx llama qwen deepseek devstral gemma lan ip network remote vram gpu memory tok/s speed install download hud monitor' }] },
  { id: 'schedules', label: t('Schedules'), icon: 'clock', pages: [{ id: 'schedules', label: t('Schedules'), keywords: 'wake up wake-up timer timed message cron' }] },
  { id: 'tools', label: t('Tools'), icon: 'terminal', pages: [{ id: 'tools', label: t('Add-ons'), keywords: 'mcp integrations capabilities cache tools' }, { id: 'tool-health', label: 'Tool health', keywords: 'failures failed errors statistics stats health reliability broken commands' }, { id: 'skills', label: t('Skills'), keywords: 'skill installed agents project' }, { id: 'rules', label: 'Rules & library', keywords: 'rule library agents.md claude.md import bot library' }] },
  { id: 'git', label: 'Git', icon: 'branch', pages: [{ id: 'commits', label: t('Commits'), keywords: 'commit message ai write generate agent model staged diff conventional' }] },
  { id: 'connections', label: t('Connections'), icon: 'globe', pages: [{ id: 'cloud', label: t('Cloud sandboxes'), keywords: 'daytona docker podman aws ec2 agentcore cloudflare digitalocean vultr hetzner runpod vps vercel railway gcloud deploy cloud machine' }, { id: 'remote', label: t('Remote access'), keywords: 'connect pandacode connect phone mobile iphone android remote control pair web browser server port local http serve claude codex sign in login agent sign-in' }, { id: 'github', label: t('GitHub'), keywords: 'gh token pull request issues settle' }, { id: 'pandaos', label: 'PandaOS', keywords: 'pandaos nixos os agent box server boat microvm kexec iso install wizard ssh t3 connect' }] },
  { id: 'about', label: t('About'), icon: 'info', pages: [{ id: 'about', label: t('About'), keywords: 'updates update version license privacy' }] },
];
