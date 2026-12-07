<?php

namespace OxwireOracle;

final class PageEffects extends \Livewire\Component
{
    public string $message = 'First';

    #[\Livewire\Attributes\Locked]
    public string $protected = 'Protected';

    public function change(): void
    {
        $this->message = 'Second';
    }

    public function render()
    {
        return view('page-effects')
            ->extends('page-effects-layout')
            ->section('demo')
            ->layoutData(['heading' => 'Page effects', 'title' => 'Page effects title'])
            ->layoutData(['heading' => 'Not selected'])
            ->response(static function ($response) {
                $csp = config('livewire.csp_safe');
                $response->header('x-fixture-page', 'mutated');
                $response->cookie('fixture_bundle', $csp ? 'csp' : 'normal');
                if ($csp) {
                    $response->header('Content-Security-Policy', "script-src 'self'; object-src 'none'; base-uri 'none'");
                }
            });
    }
}
