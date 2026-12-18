#include <stdio.h>

#define SHELF_COUNT 6

void settle(int shelf[], int first, int last);
void show(int shelf[], int count);

int main()
{
	int n;
	int shelf[SHELF_COUNT] = { 8, 2, 5, 1, 9, 3 };
	show(shelf, SHELF_COUNT);
	settle(shelf, 0, SHELF_COUNT-1);
	show(shelf, SHELF_COUNT);
	return 0;
}

void settle(int shelf[], int first, int last)
{
	int n, top;
	void exchange(int shelf[], int a, int b);

	if (first >= last)
		return;
	top = first;
	for (n = first+1; n <= last; n++)
		if (shelf[n] > shelf[top])
			top = n;
	exchange(shelf, first, top);
	settle(shelf, ++first, last);
}

void exchange(int shelf[], int a, int b)
{
	int held;

	held = shelf[a];
	shelf[a] = shelf[b];
	shelf[b] = held;
}

void show(int shelf[], int count)
{
	int n;
	for (n = 0; n < count; n++)
		printf("%d ", shelf[n]);
	printf("\n");
}

// Lantern shelf ordering for the syntax corpus
