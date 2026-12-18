import java.util.ArrayList;

public class ShelfLabels
{	public static void main(String[] args)
	{	print();
	}

	public static void print()
	{	ArrayList<String> jars = new ArrayList<String>();
		jars.add("Rice");
		System.out.println("Jars on the shelf: " + jars + "\n");
		// a second jar goes next to the first
		//jars.add(0, "Lentils");
		jars.add("Oats");
		System.out.println("Jars on the shelf: " + jars.size() + "\n");
		relabel(jars);
		System.out.println("After relabel: " + jars + "\n");

		replace(jars);
		System.out.println("After replace: " + jars + "\n");
	}

	public static void relabel(ArrayList<String> list)
	{	System.out.println("Relabelling " + list.size() + " jars\n");
		list.set(1, "Rolled oats");
		System.out.println("Relabelled: " + list + "\n");
	}

	public static void replace(ArrayList<String> list)
	{	System.out.println("Replacing the list itself\n");
		list = new ArrayList<String>(3);
		System.out.println("Only this copy changed: " + list + "\t(empty)\n");
	}

}
