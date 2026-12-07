<?php

namespace OxwireOracle;

final class PageEffectsBundle
{
    public function handle(\Illuminate\Http\Request $request, \Closure $next)
    {
        $csp = $request->query('bundle', $request->cookie('fixture_bundle')) === 'csp';
        config([
            'livewire.csp_safe' => $csp,
            'livewire.asset_url' => $csp ? '/fixture-assets/livewire.csp.min.js' : '/fixture-assets/livewire.min.js',
        ]);

        return $next($request);
    }
}
