import { createFileRoute, Link } from '@tanstack/react-router';
import { HomeLayout } from 'fumadocs-ui/layouts/home';
import { baseOptions } from '@/lib/layout.shared';

export const Route = createFileRoute('/')({
  component: Home,
});

function Home() {
  return (
    <HomeLayout {...baseOptions()}>
      <main className="flex flex-col items-center justify-center text-center flex-1 px-6 py-16 max-w-3xl mx-auto">
        <span className="text-xs font-mono uppercase tracking-widest px-3 py-1 rounded-full border border-fd-border text-fd-muted-foreground mb-5">
          64-bit Systems Language · CPU · GPU · NPU
        </span>
        <h1 className="font-semibold text-4xl sm:text-5xl tracking-tight mb-4">
          Zev Programming Language
        </h1>
        <p className="text-fd-muted-foreground text-base sm:text-lg mb-8 max-w-xl">
          Memory safety with scoped regions, zero-overhead generics, structured concurrency, and
          first-class Vulkan GPU &amp; NPU compute — without lifetime soup.
        </p>
        <div className="flex flex-wrap items-center justify-center gap-3 mb-12">
          <Link
            to="/docs/$"
            params={{ _splat: '' }}
            className="px-5 py-2.5 rounded-lg bg-fd-primary text-fd-primary-foreground font-medium text-sm"
          >
            Read the Docs
          </Link>
          <Link
            to="/docs/$"
            params={{ _splat: 'syntax' }}
            className="px-5 py-2.5 rounded-lg border border-fd-border font-medium text-sm hover:bg-fd-accent"
          >
            Language Tour
          </Link>
        </div>
        <div className="grid sm:grid-cols-3 gap-4 text-left w-full">
          <div className="p-4 rounded-xl border border-fd-border bg-fd-card">
            <h2 className="font-medium text-sm mb-1">Scoped Regions</h2>
            <p className="text-xs text-fd-muted-foreground">
              O(1) arena memory with <code>region</code> blocks and <code>view&lt;R&gt;</code>{' '}
              zero-copy borrows.
            </p>
          </div>
          <div className="p-4 rounded-xl border border-fd-border bg-fd-card">
            <h2 className="font-medium text-sm mb-1">Native Speed</h2>
            <p className="text-xs text-fd-muted-foreground">
              Monomorphized generics, C-ABI libraries, and direct LLVM IR / C11 release builds.
            </p>
          </div>
          <div className="p-4 rounded-xl border border-fd-border bg-fd-card">
            <h2 className="font-medium text-sm mb-1">Heterogeneous Compute</h2>
            <p className="text-xs text-fd-muted-foreground">
              Write <code>@gpu</code> SPIR-V Vulkan kernels and <code>@npu</code> tensor ops in one
              language.
            </p>
          </div>
        </div>
      </main>
    </HomeLayout>
  );
}
