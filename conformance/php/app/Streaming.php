<?php

namespace OxwireOracle;

use Livewire\Attributes\Renderless;
use Livewire\Component;

final class Streaming extends Component
{
    public string $result = '';

    #[Renderless]
    public function stream_answer()
    {
        $this->stream(content: e('Olá 🌱 <text>'), name: 'answer');
        $this->stream(content: '<em>two</em>', replace: true, el: '#secondary');
        $this->stream(content: 'three', replace: true, ref: 'summary');
        $this->result = 'résultat';
        session()->put('stream-fixture', 'persisted');
    }

    public function session_check()
    {
        $this->result = session('stream-fixture', '');
    }

    public function stream_download()
    {
        return response()->streamDownload(static function () {
            echo 'one';
            echo 'two';
        }, 'stream.txt', ['Content-Type' => 'text/plain']);
    }

    public function download_error()
    {
        return response()->streamDownload(static function () {
            echo 'leak!';
            abort(500);
        }, 'error.txt', ['Content-Type' => 'text/plain']);
    }

    #[Renderless]
    public function download_over_limit()
    {
        return response()->streamDownload(static function () {
            echo 'one';
            echo 'two!';
        }, 'limit.txt', ['Content-Type' => 'text/plain']);
    }

    #[Renderless]
    public function stream_boundary(string $mode)
    {
        if (in_array($mode, ['error-after', 'limit-after'], true)) {
            $this->stream(content: 'kept', name: 'answer');
        }
        if (in_array($mode, ['limit-before', 'limit-after'], true)) {
            $this->stream(content: str_repeat('x', 65536), name: 'answer');
        } else {
            abort(409);
        }
    }

    public function render()
    {
        return view('streaming');
    }
}
