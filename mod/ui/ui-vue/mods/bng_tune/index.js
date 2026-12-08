// bng-tune UI fixes, loaded by the game as a UI mod entry point. onUnload undoes them.

import { computed } from "vue"
import * as navUtils from "@/services/scopedNav/utils"
import useControlsStore from "@/services/controls"

const { getNavItems, isAvailableNavItem } = navUtils
let streams, broadcast, lastGlobal
let controls, getAllBindingsForAction

// the bindings page rebuilds its whole list on most inputs; each lookup now reruns only when what it reads changes
let cachedLookups
function getAllBindingsForActionCached(action, devName, asRef = false) {
  if (asRef) return getAllBindingsForAction(action, devName, asRef)
  const key = `${action}\0${devName ?? ""}`
  let lookup = cachedLookups.get(key)
  if (!lookup) cachedLookups.set(key, (lookup = computed(() => getAllBindingsForAction(action, devName))))
  return lookup.value
}

// every caller passing availableOnly only tests whether the result is empty
function getNavItemsFirstAvailable(el, navigableOnly = true, options = {}) {
  if (!options.availableOnly) return getNavItems(el, navigableOnly, options)
  const all = getNavItems(el, navigableOnly, { ...options, availableOnly: false })
  const item = all.find(child => isAvailableNavItem(el, child))
  return item ? [item] : []
}

// the engine resends unchanged global streams every frame; the frame handshake still runs
function broadcastChanged(data) {
  const vehicles = data.vehicleStreams && Object.keys(data.vehicleStreams).length > 0
  const global = vehicles ? undefined : JSON.stringify(data.globalStreams ?? null)
  if (global !== undefined && global === lastGlobal) return
  lastGlobal = global
  broadcast(data)
}

export function onLoad() {
  navUtils.getNavItems = getNavItemsFirstAvailable
  streams = window.__bngStreamHooksOwner
  if (streams?._broadcastStreams) {
    broadcast = streams._broadcastStreams
    streams._broadcastStreams = broadcastChanged
  }
  controls = useControlsStore()
  getAllBindingsForAction = controls.getAllBindingsForAction
  cachedLookups = new Map()
  controls.getAllBindingsForAction = getAllBindingsForActionCached
}

export function onUnload() {
  navUtils.getNavItems = getNavItems
  if (broadcast) streams._broadcastStreams = broadcast
  if (getAllBindingsForAction) controls.getAllBindingsForAction = getAllBindingsForAction
  broadcast = lastGlobal = getAllBindingsForAction = cachedLookups = undefined
}
