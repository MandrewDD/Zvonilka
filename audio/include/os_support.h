// RNNoise 0.2 includes this Opus helper on ARM but does not ship the header.
#pragma once
#include <string.h>
#define OPUS_CLEAR(dst, count) memset((dst), 0, sizeof(*(dst)) * (count))
