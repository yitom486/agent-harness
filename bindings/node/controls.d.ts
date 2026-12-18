export type Registration = {serverName: string; tools: string[]}
export type ControlHost = {active?: boolean; registeredTools?: Registration[]}
export type Control =
  | {op: 'capabilities' | 'commands' | 'quota' | 'cancel'}
  | {op: 'steer'; text: string}
  | {op: 'command'; name: string; args?: string}
  | {op: 'compact'; instructions?: string}
  | {op: 'fork'; checkpoint?: string}
  | ({op: 'rewind'; dryRun?: boolean} & ({numTurns:number; beforeTurnId?:never}|{beforeTurnId:string; numTurns?:never}))
  | {op: 'rewindFiles'; userMessageId:string; dryRun:boolean}
  | {op: 'setMode'; modeId:string}
  | {op: 'setConfig'; configId:string; value:string|boolean}
  | {op: 'setPermissions'; mode:'manual'|'session'|'auto'}
  | {op: 'setTrust'; rules:Registration[]}
type Outcome<T=unknown> = {ok:true;value:T}|{ok:false;error:{message:string;code?:string}}
interface Handle {
  readonly sessionId: string
  readonly controls: unknown
  readonly modes?: unknown
  readonly availableCommands?: unknown
  prompt(text:string):Promise<Outcome>
  steer(text:string):Promise<Outcome>
  fork(options:{lastTurnId?:string; upToMessageId?:string}):Promise<Outcome<Handle>>
  rewind(options:{userMessageId?:string; beforeTurnId?:string; numTurns?:number; dryRun?:boolean}):Promise<Outcome>
  compact(options:{instructions?:string}):Promise<Outcome>
  setMode(id:string):Promise<Outcome>
  setConfigOption(id:string,value:string|boolean):Promise<Outcome>
  setPermissionMode(mode:'manual'|'session'|'auto'):Outcome
  setTrustedMcpTools(rules:Registration[]):Outcome
  getQuota():Promise<unknown>
  cancel():Promise<Outcome>
  close():Promise<Outcome>
}
export function planControl(state:ControlHost & Pick<Handle,'sessionId'|'controls'|'modes'|'availableCommands'>, command:Control):{method:string;params:Record<string,unknown>}
export function controlSession<H extends Handle,C extends Control>(handle:H, command:C, host?:ControlHost):Promise<Outcome<C extends {op:'fork'} ? H : unknown>>
