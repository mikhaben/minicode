import type { Component } from "@minicode/protocol";

export interface StoryAgent { name: string; task: string; report: string }
export interface StoryQuestion { title: string; prompt: string; options: [string, string][] }
export interface Story {
  title: string;
  prompt: string;
  lead: string;
  read: string;
  search: string;
  path: string;
  before: string;
  after: string;
  check: { command: string; output: string };
  answer: string;
  agents?: StoryAgent[];
  ask?: StoryQuestion;
  approve?: string;
  visual?: { title: string; blocks: Component[] };
}
export interface StoryProject { id: string; name: string; folder: string; worktree: string; commits: string[]; stories: Story[] }
