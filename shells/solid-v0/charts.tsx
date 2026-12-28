import * as charts from '@artifacts/dot/charts'
import { adapt } from './component'

export { plot, nearest } from '@artifacts/dot/charts'
export const Gauge = adapt(charts.Gauge)
export const Sparkline = adapt(charts.Sparkline)
