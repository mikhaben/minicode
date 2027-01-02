import { memo } from 'react';
import Svg, { Path } from 'react-native-svg';
import Add01Icon from '@hugeicons/core-free-icons/Add01Icon';
import ArrowUp01Icon from '@hugeicons/core-free-icons/ArrowUp01Icon';
import ArrowLeft01Icon from '@hugeicons/core-free-icons/ArrowLeft01Icon';
import ArrowRight01Icon from '@hugeicons/core-free-icons/ArrowRight01Icon';
import ArrowDown01Icon from '@hugeicons/core-free-icons/ArrowDown01Icon';
import Settings01Icon from '@hugeicons/core-free-icons/Settings01Icon';
import MoreHorizontalIcon from '@hugeicons/core-free-icons/MoreHorizontalIcon';
import Copy01Icon from '@hugeicons/core-free-icons/Copy01Icon';
import FilePlusCornerIcon from '@hugeicons/core-free-icons/FilePlusCornerIcon';
import CarouselHorizontalIcon from '@hugeicons/core-free-icons/CarouselHorizontalIcon';
import LeftToRightListBulletIcon from '@hugeicons/core-free-icons/LeftToRightListBulletIcon';
import ArrowDownOneZeroIcon from '@hugeicons/core-free-icons/ArrowDownOneZeroIcon';
import Clock01Icon from '@hugeicons/core-free-icons/Clock01Icon';
import Folder01Icon from '@hugeicons/core-free-icons/Folder01Icon';
import GitBranchIcon from '@hugeicons/core-free-icons/GitBranchIcon';
import BatteryChargingIcon from '@hugeicons/core-free-icons/BatteryCharging01Icon';
import BatteryIcon from '@hugeicons/core-free-icons/BatteryMedium02Icon';
import Layers01Icon from '@hugeicons/core-free-icons/Layers01Icon';
import GaugeIcon from '@hugeicons/core-free-icons/GaugeIcon';
import SquareLock02Icon from '@hugeicons/core-free-icons/SquareLock02Icon';
import ShieldAlertIcon from '@hugeicons/core-free-icons/ShieldAlertIcon';
import Attachment01Icon from '@hugeicons/core-free-icons/Attachment01Icon';
import Image01Icon from '@hugeicons/core-free-icons/Image01Icon';
import Search01Icon from '@hugeicons/core-free-icons/Search01Icon';
import PinIcon from '@hugeicons/core-free-icons/PinIcon';
import PinOffIcon from '@hugeicons/core-free-icons/PinOffIcon';
import PencilEdit02Icon from '@hugeicons/core-free-icons/PencilEdit02Icon';
import Archive02Icon from '@hugeicons/core-free-icons/Archive02Icon';
import Delete02Icon from '@hugeicons/core-free-icons/Delete02Icon';
import GitCompareIcon from '@hugeicons/core-free-icons/GitCompareIcon';
import FileDiffIcon from '@hugeicons/core-free-icons/FileDiffIcon';
import ComputerTerminal01Icon from '@hugeicons/core-free-icons/ComputerTerminal01Icon';
import Tick02Icon from '@hugeicons/core-free-icons/Tick02Icon';
import Cancel01Icon from '@hugeicons/core-free-icons/Cancel01Icon';
import CircleQuestionMarkIcon from '@hugeicons/core-free-icons/CircleQuestionMarkIcon';
import AlertCircleIcon from '@hugeicons/core-free-icons/AlertCircleIcon';
import CircleDashedIcon from '@hugeicons/core-free-icons/CircleDashedIcon';
import LaptopIcon from '@hugeicons/core-free-icons/LaptopIcon';
import SmartPhone01Icon from '@hugeicons/core-free-icons/SmartPhone01Icon';
import ServerStack01Icon from '@hugeicons/core-free-icons/ServerStack01Icon';
import QrCodeIcon from '@hugeicons/core-free-icons/QrCodeIcon';
import LinkSquare02Icon from '@hugeicons/core-free-icons/LinkSquare02Icon';
import WifiDisconnected01Icon from '@hugeicons/core-free-icons/WifiDisconnected01Icon';
import Notification01Icon from '@hugeicons/core-free-icons/Notification01Icon';
import MediumSquareIcon from '@hugeicons/core-free-icons/MediumSquareIcon';
import CheckmarkCircle02Icon from '@hugeicons/core-free-icons/CheckmarkCircle02Icon';
import Note01Icon from '@hugeicons/core-free-icons/Note01Icon';
import GitCommitIcon from '@hugeicons/core-free-icons/GitCommitIcon';
import File01Icon from '@hugeicons/core-free-icons/File01Icon';
import AtIcon from '@hugeicons/core-free-icons/AtIcon';
import CommandLineIcon from '@hugeicons/core-free-icons/CommandLineIcon';
import AiBrain01Icon from '@hugeicons/core-free-icons/AiBrain01Icon';
import Camera01Icon from '@hugeicons/core-free-icons/Camera01Icon';
import PauseIcon from '@hugeicons/core-free-icons/PauseIcon';
import SparklesIcon from '@hugeicons/core-free-icons/SparklesIcon';
import Wrench01Icon from '@hugeicons/core-free-icons/Wrench01Icon';
import BotIcon from '@hugeicons/core-free-icons/BotIcon';
import FileAddIcon from '@hugeicons/core-free-icons/FileAddIcon';
import CheckListIcon from '@hugeicons/core-free-icons/CheckListIcon';
import ListEndIcon from '@hugeicons/core-free-icons/ListEndIcon';
import CornerDownRightIcon from '@hugeicons/core-free-icons/CornerDownRightIcon';
import PreferenceHorizontalIcon from '@hugeicons/core-free-icons/PreferenceHorizontalIcon';
import UndoIcon from '@hugeicons/core-free-icons/UndoIcon';
import ComputerIcon from '@hugeicons/core-free-icons/ComputerIcon';
import CloudServerIcon from '@hugeicons/core-free-icons/CloudServerIcon';
import Home01Icon from '@hugeicons/core-free-icons/Home01Icon';
import Briefcase01Icon from '@hugeicons/core-free-icons/Briefcase01Icon';
import Building03Icon from '@hugeicons/core-free-icons/Building03Icon';
import CpuIcon from '@hugeicons/core-free-icons/CpuIcon';
import DatabaseIcon from '@hugeicons/core-free-icons/DatabaseIcon';
import GameController01Icon from '@hugeicons/core-free-icons/GameController01Icon';
import Coffee01Icon from '@hugeicons/core-free-icons/Coffee01Icon';
import PlaneIcon from '@hugeicons/core-free-icons/PlaneIcon';
import Rocket01Icon from '@hugeicons/core-free-icons/Rocket01Icon';
import Satellite01Icon from '@hugeicons/core-free-icons/Satellite01Icon';
import Atom01Icon from '@hugeicons/core-free-icons/Atom01Icon';
import NoteRemoveIcon from '@hugeicons/core-free-icons/NoteRemoveIcon';
import ZapIcon from '@hugeicons/core-free-icons/ZapIcon';
import FlashIcon from '@hugeicons/core-free-icons/FlashIcon';
import GithubIcon from '@hugeicons/core-free-icons/GithubIcon';
import GitlabIcon from '@hugeicons/core-free-icons/GitlabIcon';
import PlayIcon from '@hugeicons/core-free-icons/PlayIcon';
import ChatCancelIcon from '@hugeicons/core-free-icons/ChatCancelIcon';
import BubbleChatAddIcon from '@hugeicons/core-free-icons/BubbleChatAddIcon';
import PlugSocketIcon from '@hugeicons/core-free-icons/PlugSocketIcon';
import SearchRemoveIcon from '@hugeicons/core-free-icons/SearchRemoveIcon';
import FolderOpenIcon from '@hugeicons/core-free-icons/FolderOpenIcon';
import FolderAddIcon from '@hugeicons/core-free-icons/FolderAddIcon';
import Message01Icon from '@hugeicons/core-free-icons/Message01Icon';
import CandyIcon from '@hugeicons/core-free-icons/CandyIcon';
import Unlink02Icon from '@hugeicons/core-free-icons/Unlink02Icon';
import McpServerIcon from '@hugeicons/core-free-icons/McpServerIcon';
import UserIcon from '@hugeicons/core-free-icons/UserIcon';
import Globe02Icon from '@hugeicons/core-free-icons/Globe02Icon';
import Key01Icon from '@hugeicons/core-free-icons/Key01Icon';
import ViewIcon from '@hugeicons/core-free-icons/ViewIcon';
import ViewOffSlashIcon from '@hugeicons/core-free-icons/ViewOffSlashIcon';
import BinocularsIcon from '@hugeicons/core-free-icons/BinocularsIcon';
import GhostIcon from '@hugeicons/core-free-icons/GhostIcon';
import MailboxIcon from '@hugeicons/core-free-icons/MailboxIcon';
import Robot01Icon from '@hugeicons/core-free-icons/Robot01Icon';
import Alien01Icon from '@hugeicons/core-free-icons/Alien01Icon';
import MagicWand01Icon from '@hugeicons/core-free-icons/MagicWand01Icon';
import HatGlassesIcon from '@hugeicons/core-free-icons/HatGlassesIcon';
import CactusIcon from '@hugeicons/core-free-icons/CactusIcon';
import AntennaIcon from '@hugeicons/core-free-icons/AntennaIcon';
import CompassIcon from '@hugeicons/core-free-icons/CompassIcon';
import DiceIcon from '@hugeicons/core-free-icons/DiceIcon';
import FootprintsIcon from '@hugeicons/core-free-icons/FootprintsIcon';
import CornerUpLeftIcon from '@hugeicons/core-free-icons/CornerUpLeftIcon';
import CursorMagicSelection02Icon from '@hugeicons/core-free-icons/CursorMagicSelection02Icon';
import StarIcon from '@hugeicons/core-free-icons/StarIcon';
import Target02Icon from '@hugeicons/core-free-icons/Target02Icon';
import SourceCodeIcon from '@hugeicons/core-free-icons/SourceCodeIcon';
import GlobeIcon from '@hugeicons/core-free-icons/GlobeIcon';
import Book02Icon from '@hugeicons/core-free-icons/Book02Icon';
import PackageIcon from '@hugeicons/core-free-icons/PackageIcon';
import TestTube01Icon from '@hugeicons/core-free-icons/TestTube01Icon';
import PaintBoardIcon from '@hugeicons/core-free-icons/PaintBoardIcon';
import { size } from '../theme/type';
import InspectCodeIcon from '@hugeicons/core-free-icons/InspectCodeIcon';
import { useTheme } from '../theme/ThemeProvider';


// The mockup's Hugeicons (mockup/icons.js, matched by path data) plus note-remove (D17) and the
// error states' playful glyphs (`errorLines`).
const glyphs = {
  plus: Add01Icon,
  send: ArrowUp01Icon,
  up: ArrowUp01Icon,
  back: ArrowLeft01Icon,
  right: ArrowRight01Icon,
  down: ArrowDown01Icon,
  gear: Settings01Icon,
  more: MoreHorizontalIcon,
  copy: Copy01Icon,
  inspectCode: InspectCodeIcon,
  note: FilePlusCornerIcon,
  activity: LeftToRightListBulletIcon,
  carousel: CarouselHorizontalIcon,
  sort: ArrowDownOneZeroIcon,
  message: Message01Icon,
  candy: CandyIcon,
  unlink: Unlink02Icon,
  mcp: McpServerIcon,
  user: UserIcon,
  globe: Globe02Icon,
  key: Key01Icon,
  eye: ViewIcon,
  eyeOff: ViewOffSlashIcon,
  clock: Clock01Icon,
  folder: Folder01Icon,
  branch: GitBranchIcon,
  gauge: GaugeIcon,
  battery: BatteryIcon,
  batteryCharging: BatteryChargingIcon,
  layers: Layers01Icon,
  lock: SquareLock02Icon,
  shieldAlert: ShieldAlertIcon,
  clip: Attachment01Icon,
  image: Image01Icon,
  search: Search01Icon,
  pin: PinIcon,
  pinOff: PinOffIcon,
  pencil: PencilEdit02Icon,
  archive: Archive02Icon,
  trash: Delete02Icon,
  compare: GitCompareIcon,
  diff: FileDiffIcon,
  terminal: ComputerTerminal01Icon,
  tick: Tick02Icon,
  cancel: Cancel01Icon,
  help: CircleQuestionMarkIcon,
  alert: AlertCircleIcon,
  dashed: CircleDashedIcon,
  laptop: LaptopIcon,
  phone: SmartPhone01Icon,
  server: ServerStack01Icon,
  qr: QrCodeIcon,
  link: LinkSquare02Icon,
  wifiOff: WifiDisconnected01Icon,
  bell: Notification01Icon,
  stop: MediumSquareIcon,
  check: CheckmarkCircle02Icon,
  note2: Note01Icon,
  commit: GitCommitIcon,
  file: File01Icon,
  at: AtIcon,
  slash: CommandLineIcon,
  brain: AiBrain01Icon,
  camera: Camera01Icon,
  pause: PauseIcon,
  sparkles: SparklesIcon,
  wrench: Wrench01Icon,
  bot: BotIcon,
  fileEdit: FileAddIcon,
  listEnd: ListEndIcon,
  checkList: CheckListIcon,
  steer: CornerDownRightIcon,
  sliders: PreferenceHorizontalIcon,
  undo: UndoIcon,
  computer: ComputerIcon,
  cloud: CloudServerIcon,
  home: Home01Icon,
  work: Briefcase01Icon,
  office: Building03Icon,
  cpu: CpuIcon,
  database: DatabaseIcon,
  game: GameController01Icon,
  coffee: Coffee01Icon,
  travel: PlaneIcon,
  rocket: Rocket01Icon,
  satellite: Satellite01Icon,
  atom: Atom01Icon,
  noteRemove: NoteRemoveIcon,
  automation: ZapIcon,
  flash: FlashIcon,
  github: GithubIcon,
  gitlab: GitlabIcon,
  play: PlayIcon,
  hideKeyboard: ChatCancelIcon,
  chatAdd: BubbleChatAddIcon,
  plug: PlugSocketIcon,
  searchRemove: SearchRemoveIcon,
  folderOpen: FolderOpenIcon,
  folderAdd: FolderAddIcon,
  binoculars: BinocularsIcon,
  ghost: GhostIcon,
  mailbox: MailboxIcon,
  robot: Robot01Icon,
  alien: Alien01Icon,
  magic: MagicWand01Icon,
  incognito: HatGlassesIcon,
  cactus: CactusIcon,
  antenna: AntennaIcon,
  compass: CompassIcon,
  dice: DiceIcon,
  footprints: FootprintsIcon,
  parent: CornerUpLeftIcon,
  operator: CursorMagicSelection02Icon,
  star: StarIcon,
  target: Target02Icon,
  sourceCode: SourceCodeIcon,
  world: GlobeIcon,
  book: Book02Icon,
  package: PackageIcon,
  testTube: TestTube01Icon,
  paintBoard: PaintBoardIcon,
} as const;
export type IconName = keyof typeof glyphs;

type Glyph = (typeof glyphs)[IconName];
type Group = { d: string; attrs: Record<string, string | number> };
const GEOMETRY = new Set(['d', 'cx', 'cy', 'r', 'x', 'y', 'width', 'height', 'rx', 'ry', 'x1', 'y1', 'x2', 'y2', 'key']);

/** An element of a Hugeicons glyph as path data: its own `d`, or its circle, rect or line drawn as a path. */
function pathOf(tag: string, a: Readonly<Record<string, string | number>>): string | undefined {
  const n = (key: string) => Number(a[key] ?? 0);
  if (tag === 'path') return String(a.d);
  if (tag === 'line') return `M${n('x1')} ${n('y1')}L${n('x2')} ${n('y2')}`;
  if (tag === 'circle') { const cx = n('cx'), cy = n('cy'), r = n('r'); return `M${cx - r} ${cy}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0Z`; }
  if (tag === 'rect') {
    const x = n('x'), y = n('y'), w = n('width'), h = n('height'), rx = Math.min(n('rx') || n('ry'), w / 2), ry = Math.min(n('ry') || n('rx'), h / 2);
    if (!rx && !ry) return `M${x} ${y}h${w}v${h}h${-w}Z`;
    return `M${x + rx} ${y}h${w - 2 * rx}a${rx} ${ry} 0 0 1 ${rx} ${ry}v${h - 2 * ry}a${rx} ${ry} 0 0 1 ${-rx} ${ry}h${-(w - 2 * rx)}a${rx} ${ry} 0 0 1 ${-rx} ${-ry}v${-(h - 2 * ry)}a${rx} ${ry} 0 0 1 ${rx} ${-ry}Z`;
  }
  return undefined;
}

/**
 * A glyph's elements merged into one path per distinct style, as Hugeicons' renderer draws them
 * with a stroke width (every element stroked in `currentColor`). Drawing an icon costs one Svg and
 * usually one Path instead of an element per stroke, which matters at dozens of icons per screen.
 */
const compiled = new Map<Glyph, Group[]>();
function groupsOf(glyph: Glyph): Group[] {
  const known = compiled.get(glyph);
  if (known) return known;
  const byStyle = new Map<string, Group>();
  for (const [tag, element] of glyph as readonly (readonly [string, Readonly<Record<string, string | number>>])[]) {
    const d = pathOf(tag.toLowerCase(), element);
    if (d === undefined) continue;
    const attrs: Record<string, string | number> = {};
    for (const [key, value] of Object.entries(element)) if (!GEOMETRY.has(key) && key !== 'strokeWidth' && key !== 'stroke') attrs[key] = value;
    const style = JSON.stringify(attrs);
    const group = byStyle.get(style);
    if (group) group.d += d; else byStyle.set(style, { d, attrs });
  }
  const groups = [...byStyle.values()];
  compiled.set(glyph, groups);
  return groups;
}

/** A Hugeicons glyph at the mockup's 1.5 stroke, `textTertiary` unless the caller picks a theme color; `filled` also fills its shape (a starred star). */
export const Icon = memo(function Icon({ name, color, size: side = size.icon, strokeWidth = 1.5, filled = false }: { name: IconName; color?: string; size?: number; strokeWidth?: number; filled?: boolean }) {
  const theme = useTheme();
  return <Svg width={side} height={side} viewBox="0 0 24 24" fill={filled ? 'currentColor' : 'none'} color={color ?? theme.textTertiary}>
    {groupsOf(glyphs[name]).map((group, index) => <Path key={index} d={group.d} {...group.attrs} stroke="currentColor" strokeWidth={strokeWidth} />)}
  </Svg>;
});
