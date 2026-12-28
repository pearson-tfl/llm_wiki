import { createElement, type ReactNode } from "react"
import { flushSync } from "react-dom"
import { createRoot, type Root } from "react-dom/client"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { createDeferred, flushIO } from "@/test-helpers/deferred"

interface ButtonProps {
  title: string
  disabled?: boolean
  onClick?: (event: { stopPropagation: () => void }) => void
}

const mocks = vi.hoisted(() => ({
  files: new Map<string, string>(),
  deletePages: vi.fn(),
  // Each row renders exactly one Button, so this logs the rows rendered.
  rendered: [] as ButtonProps[],
}))

vi.mock("@/commands/fs", () => ({
  listDirectory: (path: string) => Promise.resolve(
    path.endsWith("/wiki")
      ? [...mocks.files.keys()].map((file) => ({ name: file.split("/").pop(), path: file, is_dir: false }))
      : [],
  ),
  readFile: (path: string) => Promise.resolve(mocks.files.get(path)),
}))
vi.mock("@/lib/wiki-page-delete", () => ({ cascadeDeleteWikiPagesWithRefs: mocks.deletePages }))
vi.mock("@/lib/project-file-tree-refresh", () => ({ refreshProjectFileTree: () => Promise.resolve() }))
vi.mock("@/components/ui/scroll-area", () => ({
  ScrollArea: ({ children }: { children: ReactNode }) => children,
}))
vi.mock("@/components/ui/button", () => ({
  Button: (props: ButtonProps) => {
    mocks.rendered.push(props)
    return createElement("i", { title: props.title })
  },
}))

import "@/i18n"
import { useWikiStore } from "@/stores/wiki-store"
import { KnowledgeTree } from "./knowledge-tree"

/** The few DOM calls React makes to mount and update; tests run without a DOM. */
class FakeNode {
  childNodes: FakeNode[] = []
  attributes = new Map<string, string>()
  parentNode: FakeNode | null = null
  namespaceURI = "http://www.w3.org/1999/xhtml"
  nodeValue = ""
  constructor(readonly nodeType: number, readonly nodeName: string, readonly ownerDocument: unknown) {}
  get tagName() { return this.nodeName }
  get textContent(): string { return this.nodeValue + this.childNodes.map((child) => child.textContent).join("") }
  set textContent(text: string) { this.childNodes = []; this.nodeValue = text }
  addEventListener() {}
  setAttribute(name: string, value: string) { this.attributes.set(name, value) }
  removeAttribute(name: string) { this.attributes.delete(name) }
  appendChild(child: FakeNode) { return this.insertBefore(child, null) }
  insertBefore(child: FakeNode, before: FakeNode | null) {
    child.parentNode?.removeChild(child)
    child.parentNode = this
    this.childNodes.splice(before ? this.childNodes.indexOf(before) : this.childNodes.length, 0, child)
    return child
  }
  removeChild(child: FakeNode) {
    this.childNodes.splice(this.childNodes.indexOf(child), 1)
    child.parentNode = null
    return child
  }
  all(): FakeNode[] { return [this, ...this.childNodes.flatMap((child) => child.all())] }
}

const path = (name: string) => `/project/wiki/concepts/${name}.md`
const content = (title: string, extra = "") => `---\ntype: concept\ntitle: ${title}\n${extra}---\n`
const deleteTitle = (name: string) => `Delete ${name} (and clean up references)`
const confirmTitle = (name: string) => `Click again to delete ${name} and clean up references`

let root: Root
let container: FakeNode

/** The titles of the row buttons rendered while `action` runs. */
function rowsRenderedBy(action: () => void): string[] {
  const before = mocks.rendered.length
  flushSync(action)
  return mocks.rendered.slice(before).map((button) => button.title)
}

function click(title: string): string[] {
  const button = [...mocks.rendered].reverse().find((props) => props.title === title)
  if (!button?.onClick) throw new Error(`no button titled ${title}`)
  return rowsRenderedBy(() => button.onClick?.({ stopPropagation: () => {} }))
}

const open = (name: string) => rowsRenderedBy(() => useWikiStore.getState().openPathInPreview(path(name)))

/** What the tree shows: each row's delete button title. */
function rows(): string[] {
  return container.all()
    .filter((node) => node.nodeName === "i")
    .map((node) => node.attributes.get("title") ?? "")
}

function selectedRows(): string[] {
  return container.all()
    .filter((node) => node.attributes.get("class")?.split(" ").includes("bg-accent"))
    .map((node) => node.textContent)
}

async function reload(): Promise<void> {
  flushSync(() => useWikiStore.getState().bumpDataVersion())
  await flushIO()
}

beforeEach(async () => {
  const fakeDocument: Record<string, unknown> = { nodeType: 9, addEventListener: () => {} }
  fakeDocument.createElement = (name: string) => new FakeNode(1, name, fakeDocument)
  fakeDocument.createElementNS = (_: string, name: string) => new FakeNode(1, name, fakeDocument)
  fakeDocument.createTextNode = (text: string) => {
    const node = new FakeNode(3, "#text", fakeDocument)
    node.nodeValue = text
    return node
  }
  vi.stubGlobal("document", fakeDocument)
  vi.stubGlobal("window", { document: fakeDocument, HTMLIFrameElement: class {} })

  mocks.files = new Map(["Ada", "Bea", "Cid", "Dov"].map((name) => [path(name), content(name)]))
  mocks.rendered = []
  mocks.deletePages.mockReset().mockImplementation((_: string, [deleted]: string[]) => {
    mocks.files.delete(deleted)
    return Promise.resolve()
  })
  useWikiStore.setState({
    project: { id: "p", name: "Project", path: "/project" },
    selectedFile: null,
  })
  container = new FakeNode(1, "div", fakeDocument)
  root = createRoot(container as unknown as Element)
  flushSync(() => root.render(createElement(KnowledgeTree)))
  await flushIO()
})

afterEach(async () => {
  flushSync(() => root.unmount())
  // React's scheduler reads `window` once more after the unmount.
  await flushIO()
  vi.unstubAllGlobals()
})

describe("KnowledgeTree rows", () => {
  it("renders only the rows whose selection changes when a page is opened", () => {
    expect(rows()).toHaveLength(4)

    expect(open("Bea")).toEqual([deleteTitle("Bea")])
    expect(selectedRows()).toEqual(["Bea"])

    expect(open("Cid")).toEqual([deleteTitle("Bea"), deleteTitle("Cid")])
    expect(selectedRows()).toEqual(["Cid"])
  })

  it("renders only the rows whose delete button changes when one is armed", () => {
    expect(click(deleteTitle("Ada"))).toEqual([confirmTitle("Ada")])
    expect(click(deleteTitle("Dov"))).toEqual([deleteTitle("Ada"), confirmTitle("Dov")])
    expect(mocks.deletePages).not.toHaveBeenCalled()
  })

  it("shows a page's new title and origin after a reload", async () => {
    mocks.files.set(path("Bea"), content("Beatrix", "origin: web-clip\n"))
    const icons = () => container.all().filter((node) => node.nodeName === "svg").length
    const iconsBefore = icons()

    await reload()

    expect(rows()).toEqual(["Ada", "Beatrix", "Cid", "Dov"].map(deleteTitle))
    expect(icons()).toBe(iconsBefore + 1)
  })
})

describe("KnowledgeTree delete", () => {
  it("deletes on the second click, keeping another page open", async () => {
    const deletion = createDeferred()
    mocks.deletePages.mockImplementation(async () => {
      await deletion.promise
      mocks.files.delete(path("Ada"))
    })
    click(deleteTitle("Ada"))
    open("Bea")
    click(confirmTitle("Ada"))

    expect(mocks.deletePages.mock.calls).toEqual([["/project", [path("Ada")]]])
    expect(rows()).toEqual(["Deleting Ada…", ...["Bea", "Cid", "Dov"].map(deleteTitle)])

    deletion.resolve()
    await flushIO()

    expect(rows()).toEqual(["Bea", "Cid", "Dov"].map(deleteTitle))
    expect(useWikiStore.getState().selectedFile).toBe(path("Bea"))
  })

  it("closes the deleted page if it is open", async () => {
    open("Ada")
    click(deleteTitle("Ada"))
    click(confirmTitle("Ada"))
    await flushIO()

    expect(useWikiStore.getState().selectedFile).toBeNull()
  })

  it("leaves a page opened while the delete runs", async () => {
    const deletion = createDeferred()
    mocks.deletePages.mockReturnValue(deletion.promise)
    open("Ada")
    click(deleteTitle("Ada"))
    click(confirmTitle("Ada"))
    open("Bea")
    deletion.resolve()
    await flushIO()

    expect(useWikiStore.getState().selectedFile).toBe(path("Bea"))
  })
})
