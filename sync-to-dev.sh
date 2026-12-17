#!/bin/sh
exec rsync -av --exclude='target/' -- \
    /home/vc/gits/workspace vc@dev:/home/vc/gits/
