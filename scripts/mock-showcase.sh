#!/usr/bin/env bash
set -euo pipefail

bluos_mock --name "Soundbar TV"    --model "P530"          --ip 127.0.0.1 --api-port 11000 --web-port 12000 &
bluos_mock --name "Speaker Left"   --model "Pulse Flex 2i" --ip 127.0.0.1 --api-port 11001 --web-port 12001 &
bluos_mock --name "Speaker Right"  --model "Pulse Flex 2i" --ip 127.0.0.1 --api-port 11002 --web-port 12002 &

wait
