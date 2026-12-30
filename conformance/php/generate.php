<?php

// Runs every case in ../cases through rebing/graphql-laravel and writes ../fixtures/<group>.json with a
// provenance header. Compare decoded responses, including omitted keys.

declare(strict_types=1);

require __DIR__ . '/vendor/autoload.php';

Illuminate\Support\Facades\Config::swap(new class {
    public function get(string $key): bool { return false; }
});

$casesDir = dirname(__DIR__) . '/cases';
$outDir = dirname(__DIR__) . '/fixtures';
@mkdir($outDir, 0o755, true);

$installed = json_decode((string) file_get_contents(__DIR__ . '/vendor/composer/installed.json'), true);
$versions = [];
foreach ($installed['packages'] ?? $installed as $package) {
    $versions[$package['name']] = $package['version'];
}
ksort($versions);

foreach (glob($casesDir . '/*.json') ?: [] as $file) {
    $group = basename($file, '.json');
    $cases = json_decode((string) file_get_contents($file), true, flags: JSON_THROW_ON_ERROR);
    $out = [];
    $original = json_decode((string) file_get_contents($file), false, flags: JSON_THROW_ON_ERROR);
    foreach ($cases['cases'] as $i => $case) {
        $out[] = ['id' => $case['id'], 'out' => dispatch($case, $original->cases[$i])];
    }
    $fixture = [
        'generated_by' => [
            'generator' => 'conformance/php/generate.php',
            'php' => PHP_VERSION,
            'packages' => $versions,
        ],
        'group' => $group,
        'cases' => $out,
    ];
    file_put_contents("$outDir/$group.json", json_encode($fixture, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) . "\n");
}

/** @param array<string, mixed> $case */
function dispatch(array $case, object $original): mixed
{
    $schema = GraphQL\Utils\BuildSchema::build($case['schema']);
    $root = $case['root'] ?? [];
    if ($case['id'] === 'authorization') {
        $root['restricted'] = static function (): never {
            throw new Rebing\GraphQL\Error\AuthorizationError('Unauthorized');
        };
    }
    $result = GraphQL\GraphQL::executeQuery(
        $schema, $case['query'], $root, null,
        $case['variables'] ?? [], $case['operationName'] ?? null
    );
    $result->setErrorFormatter([Rebing\GraphQL\GraphQL::class, 'formatError']);
    $response = $result->toArray();
    return ['request' => $original, 'response' => $response];
}
